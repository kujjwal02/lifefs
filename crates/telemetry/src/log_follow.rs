//! Follows another process's daily log file: each read returns the whole lines that service
//! appended since the last read. The desktop follows the native host's file this way, since the
//! host is a separate process and its lines never pass the desktop's tap.
//!
//! Following starts at the end of the day's file, so only lines written after the start come
//! back; the reader of a live feed has no use for a replay. A line still being written stays
//! back until its newline arrives. A missing file reads as empty. The day rolls over a few
//! seconds after UTC midnight, so a line stamped just before midnight but written after it is
//! still read from the old day's file.

use std::fs::File;
use std::io::{ErrorKind, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use jiff::civil::Date;

use crate::log_file::{daily_file_path, utc_date};
use crate::resource::Service;

/// How long after UTC midnight the old day's file is still read.
const DAY_ROLL_GRACE: Duration = Duration::from_secs(5);
/// One read takes at most this much; the rest waits for the next read.
const MAX_READ_BYTES: u64 = 1024 * 1024;

/// Reads the lines a service appends to its daily log files in one folder.
#[derive(Debug)]
pub struct DailyLogFollower {
    dir: PathBuf,
    service: Service,
    day: Date,
    position: FilePosition,
}

/// Where the next read of the followed day's file begins.
#[derive(Debug)]
enum FilePosition {
    /// The start day's file existed but could not be read, so its end is not known yet. The
    /// next read that succeeds starts following there.
    EndUnknown,
    At {
        offset: u64,
        tail: LineTail,
    },
}

/// The bytes past the last newline read.
#[derive(Debug)]
enum LineTail {
    Complete,
    /// The start of a line whose newline is not written yet.
    Partial(Vec<u8>),
    /// Following started inside a line, which is skipped up to its newline.
    SkippingStartedLine,
}

impl DailyLogFollower {
    /// Follows `service`'s files in `dir` from the end of the file for `now`'s UTC day.
    #[must_use]
    pub fn from_end(dir: PathBuf, service: Service, now: Timestamp) -> Self {
        let mut follower = Self {
            dir,
            service,
            day: utc_date(now),
            position: FilePosition::EndUnknown,
        };
        // A failure here is retried by the first read, which reports it.
        let _retried = follower.find_end();
        follower
    }

    /// The whole lines appended since the last read, each ending in its newline, oldest first.
    ///
    /// # Errors
    ///
    /// The I/O error when the followed file exists but cannot be read. The next read tries
    /// again from the same place.
    pub fn read_new_lines(&mut self, now: Timestamp) -> std::io::Result<Vec<Vec<u8>>> {
        if matches!(self.position, FilePosition::EndUnknown) {
            self.find_end()?;
            return Ok(Vec::new());
        }
        let (mut lines, read_to) = self.read_followed_day()?;
        // The old day's file is read to its end before the day rolls, so no line in it is lost.
        if let (ReadTo::End, Some(next_day)) = (read_to, next_day(self.day, now)) {
            self.day = next_day;
            self.position = FilePosition::At {
                offset: 0,
                tail: LineTail::Complete,
            };
            lines.extend(self.read_followed_day()?.0);
        }
        Ok(lines)
    }

    fn followed_path(&self) -> PathBuf {
        daily_file_path(&self.dir, self.service, day_start(self.day))
    }

    fn find_end(&mut self) -> std::io::Result<()> {
        self.position = match end_of(&self.followed_path()) {
            Ok(position) => position,
            Err(error) => {
                self.position = FilePosition::EndUnknown;
                return Err(error);
            }
        };
        Ok(())
    }

    fn read_followed_day(&mut self) -> std::io::Result<(Vec<Vec<u8>>, ReadTo)> {
        let path = self.followed_path();
        let FilePosition::At { offset, tail } = &mut self.position else {
            return Ok((Vec::new(), ReadTo::Cap));
        };
        match read_from(&path, offset)? {
            Appended::Bytes { bytes, read_to } => Ok((split_lines(tail, &bytes), read_to)),
            Appended::Shrunk => {
                // The file was replaced by a shorter one, so following starts over at its start.
                *offset = 0;
                *tail = LineTail::Complete;
                Ok((Vec::new(), ReadTo::Cap))
            }
        }
    }
}

/// How far one read of a file got.
#[derive(Debug, Clone, Copy)]
enum ReadTo {
    End,
    /// `MAX_READ_BYTES` stopped it, or the file changed under it.
    Cap,
}

enum Appended {
    Bytes {
        bytes: Vec<u8>,
        read_to: ReadTo,
    },
    /// The file is now shorter than the offset.
    Shrunk,
}

/// The day to follow next, once `now` is past `followed`'s midnight by the grace.
fn next_day(followed: Date, now: Timestamp) -> Option<Date> {
    let graced = now.checked_sub(DAY_ROLL_GRACE).unwrap_or(now);
    let today = utc_date(graced);
    (today > followed).then_some(today)
}

fn day_start(day: Date) -> Timestamp {
    day.to_zoned(jiff::tz::TimeZone::UTC)
        .map_or(Timestamp::UNIX_EPOCH, |zoned| zoned.timestamp())
}

/// The end of the file at `path`. A file whose last line has no newline yet is followed from
/// that line's end, so its start is skipped.
fn end_of(path: &Path) -> std::io::Result<FilePosition> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(FilePosition::At {
                offset: 0,
                tail: LineTail::Complete,
            });
        }
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    let tail = match length.checked_sub(1) {
        None => LineTail::Complete,
        Some(last_byte_at) => {
            file.seek(SeekFrom::Start(last_byte_at))?;
            let mut last_byte = [0_u8; 1];
            file.read_exact(&mut last_byte)?;
            if last_byte == *b"\n" {
                LineTail::Complete
            } else {
                LineTail::SkippingStartedLine
            }
        }
    };
    Ok(FilePosition::At {
        offset: length,
        tail,
    })
}

/// The bytes past `offset`, at most `MAX_READ_BYTES`, and `offset` moved past them. A missing
/// file reads as empty.
fn read_from(path: &Path, offset: &mut u64) -> std::io::Result<Appended> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(Appended::Bytes {
                bytes: Vec::new(),
                read_to: ReadTo::End,
            });
        }
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    let Some(unread) = length.checked_sub(*offset) else {
        return Ok(Appended::Shrunk);
    };
    let mut bytes = Vec::new();
    if unread > 0 {
        file.seek(SeekFrom::Start(*offset))?;
        file.take(unread.min(MAX_READ_BYTES))
            .read_to_end(&mut bytes)?;
    }
    let bytes_read = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    *offset = offset.saturating_add(bytes_read);
    let read_to = if bytes_read == unread {
        ReadTo::End
    } else {
        ReadTo::Cap
    };
    Ok(Appended::Bytes { bytes, read_to })
}

/// Splits `appended` into whole lines, joined to the tail before it, and keeps the bytes past
/// the last newline as the new tail.
fn split_lines(tail: &mut LineTail, appended: &[u8]) -> Vec<Vec<u8>> {
    let mut lines = Vec::new();
    let mut rest = appended;
    while let Some(newline_at) = rest.iter().position(|byte| *byte == b'\n') {
        let (line_end, after) = rest.split_at(newline_at.saturating_add(1));
        rest = after;
        match std::mem::replace(tail, LineTail::Complete) {
            LineTail::Complete => lines.push(line_end.to_vec()),
            LineTail::Partial(mut started) => {
                started.extend_from_slice(line_end);
                lines.push(started);
            }
            LineTail::SkippingStartedLine => {}
        }
    }
    if !rest.is_empty() {
        match tail {
            LineTail::Complete => *tail = LineTail::Partial(rest.to_vec()),
            LineTail::Partial(started) => started.extend_from_slice(rest),
            LineTail::SkippingStartedLine => {}
        }
    }
    lines
}
