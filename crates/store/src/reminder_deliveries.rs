//! Reminder deliveries (mrec spec 7.3): the claim a desktop stores before it submits a
//! notification, and what became of the submission. Every state change goes through
//! `lifefs_core::reminder::step`. Rows hold the occurrence key only, never a title.
//!
//! Queries bind at run time (`sqlx::query`), so the offline cache does not cover them.

use jiff::Timestamp;
use lifefs_core::reminder::{
    DeliveryProgress, OccurrenceKey, ReminderDelivery, ReminderDeliveryEvent,
    ReminderDeliveryState, ReminderStage, StoredDelivery, step,
};
use lifefs_core::{ClosedSet as _, SourceKind};
use sqlx::{PgConnection, Row as _};
use time::OffsetDateTime;

use crate::{Error, Result, Store, StoredObservation, clock};

/// How long a delivery row stays after its band ends, as mrec kept its receipts. Only rows of open
/// bands are read, so older rows answer nothing and are deleted at the next claim.
const DELIVERY_RETENTION: jiff::SignedDuration = jiff::SignedDuration::from_hours(7 * 24);

/// Whether a claim took the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderClaim {
    /// This caller holds the stage and may submit the notification.
    Claimed { attempts: u8 },
    /// The stage is claimed, delivered, given up, or waits for a retry that is not due.
    AlreadyHeld,
    /// The stage's band ended before the claim arrived, as after the Mac slept. No banner shows.
    BandClosed,
}

/// What the OS did with a claimed notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderOutcome {
    Accepted,
    Rejected,
    /// A timeout, or the desktop dropped the claim before it submitted.
    Unknown,
}

/// A call that is open now, as reminders read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCall {
    /// The Meet code or the huddle id.
    pub meeting_key: String,
    pub started_at: Timestamp,
    pub pause: OpenCallPause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenCallPause {
    Running,
    Paused,
}

struct DeliveryRow {
    progress: DeliveryProgress,
    stage_closes_at: Timestamp,
}

impl Store {
    /// Claims one stage of one occurrence: inserts the row, or takes a retry that is due. Deletes
    /// the rows whose band ended more than [`DELIVERY_RETENTION`] ago first.
    ///
    /// # Errors
    /// [`Error::Database`], or [`Error::Corrupt`] for a stored row outside its constraints.
    pub async fn claim_reminder(
        &self,
        occurrence_key: &OccurrenceKey,
        stage: ReminderStage,
        stage_closes_at: Timestamp,
    ) -> Result<ReminderClaim> {
        let mut transaction = self.pool.begin().await?;
        let now = clock::now(&mut transaction).await?;
        prune(&mut transaction, now).await?;
        let row = locked(&mut transaction, occurrence_key, stage).await?;
        let closes_at = row
            .as_ref()
            .map_or(stage_closes_at, |row| row.stage_closes_at);
        let claim = match row {
            // A claim that arrives after the band (the Mac slept) shows no late banner.
            _ if now >= closes_at => ReminderClaim::BandClosed,
            None => insert_first(&mut transaction, occurrence_key, stage, stage_closes_at).await?,
            Some(row) => match step(&row.progress, &ReminderDeliveryEvent::Reclaimed { at: now }) {
                Ok(next) => {
                    update(&mut transaction, occurrence_key, stage, &next).await?;
                    ReminderClaim::Claimed {
                        attempts: next.attempts,
                    }
                }
                // The lifecycle refuses a second claim: that is the answer, not a failure.
                Err(_) => ReminderClaim::AlreadyHeld,
            },
        };
        transaction.commit().await?;
        Ok(claim)
    }

    /// Whether the stage has a delivery row: some device claimed it.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn is_reminder_claimed(
        &self,
        occurrence_key: &OccurrenceKey,
        stage: ReminderStage,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM reminder_deliveries
                            WHERE occurrence_key = $1 AND stage = $2)",
        )
        .bind(occurrence_key.as_str())
        .bind(stage.as_str())
        .fetch_one(&self.pool)
        .await?)
    }

    /// Records what became of a claimed submission and returns the new state.
    ///
    /// # Errors
    /// [`Error::Invalid`] when the stage has no claim or its state does not take the outcome,
    /// [`Error::Database`].
    pub async fn record_reminder_outcome(
        &self,
        occurrence_key: &OccurrenceKey,
        stage: ReminderStage,
        outcome: ReminderOutcome,
    ) -> Result<ReminderDelivery> {
        let mut transaction = self.pool.begin().await?;
        let now = clock::now(&mut transaction).await?;
        let row = locked(&mut transaction, occurrence_key, stage)
            .await?
            .ok_or(Error::Invalid {
                field: "occurrence_key",
                reason: "this stage has no claim",
            })?;
        let event = match outcome {
            ReminderOutcome::Accepted => ReminderDeliveryEvent::Accepted,
            ReminderOutcome::Rejected => ReminderDeliveryEvent::Rejected {
                at: now,
                stage_closes_at: row.stage_closes_at,
            },
            ReminderOutcome::Unknown => ReminderDeliveryEvent::OutcomeUnknown,
        };
        let next = match step(&row.progress, &event) {
            Ok(next) => next,
            Err(_) if is_left_by(outcome, row.progress.delivery) => {
                transaction.commit().await?;
                return Ok(row.progress.delivery);
            }
            Err(_) => {
                return Err(Error::Invalid {
                    field: "outcome",
                    reason: "the delivery is not claimed",
                });
            }
        };
        update(&mut transaction, occurrence_key, stage, &next).await?;
        transaction.commit().await?;
        Ok(next.delivery)
    }

    /// The deliveries of every stage whose band is still open at `now`.
    ///
    /// # Errors
    /// [`Error::Database`], or a stored-value error for a row outside its constraints.
    pub async fn open_reminder_deliveries(&self, now: Timestamp) -> Result<Vec<StoredDelivery>> {
        let rows = sqlx::query(
            "SELECT occurrence_key, stage, state, retry_at FROM reminder_deliveries
             WHERE stage_closes_at > $1",
        )
        .bind(clock::to_db(now, "now")?)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                let key: String = row.try_get("occurrence_key")?;
                let stage: String = row.try_get("stage")?;
                Ok(StoredDelivery {
                    occurrence_key: OccurrenceKey::parse(&key).map_err(|_| Error::Corrupt {
                        field: "occurrence_key",
                    })?,
                    stage: stage.parse::<ReminderStage>()?,
                    delivery: delivery_of(row)?,
                })
            })
            .collect()
    }

    /// The newest stored version of every Google Calendar event with a version observed in
    /// `observed_from..=observed_to`. A stream is one event, and a version that moved out of
    /// the window still wins. Newest is the last stored: observation ids are time-ordered UUIDs,
    /// and a pull stores an event's versions in the order Google updated them. One row per event,
    /// so no cap cuts the newest versions.
    ///
    /// # Errors
    /// [`Error::Database`], or a stored-value error.
    pub async fn latest_calendar_versions(
        &self,
        observed_from: Timestamp,
        observed_to: Timestamp,
    ) -> Result<Vec<StoredObservation>> {
        let rows = sqlx::query(
            "SELECT DISTINCT ON (stream_key) id, external_id, stream_key, observed_at, body
             FROM observations
             WHERE source_id = $1 AND stream_key IN (
                 SELECT stream_key FROM observations
                 WHERE source_id = $1 AND observed_at BETWEEN $2 AND $3)
             ORDER BY stream_key, id DESC",
        )
        .bind(SourceKind::GoogleCalendar.as_str())
        .bind(clock::to_db(observed_from, "observed_from")?)
        .bind(clock::to_db(observed_to, "observed_to")?)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                let observed_at: OffsetDateTime = row.try_get("observed_at")?;
                Ok(StoredObservation {
                    id: lifefs_core::ObservationId::from_uuid(row.try_get("id")?),
                    external_id: row.try_get("external_id")?,
                    stream_key: row.try_get("stream_key")?,
                    observed_at: clock::from_db(observed_at, "observed_at")?,
                    body: row.try_get("body")?,
                })
            })
            .collect()
    }

    /// Every call that is recording or paused. A detected call records nothing yet, so it
    /// never suppresses a reminder.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn open_calls(&self) -> Result<Vec<OpenCall>> {
        let rows = sqlx::query(
            "SELECT meeting_key, started_at, (state = 'paused') AS is_paused FROM calls
             WHERE state IN ('recording', 'paused')",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                let is_paused: bool = row.try_get("is_paused")?;
                let started_at: OffsetDateTime = row.try_get("started_at")?;
                Ok(OpenCall {
                    meeting_key: row.try_get("meeting_key")?,
                    started_at: clock::from_db(started_at, "started_at")?,
                    pause: if is_paused {
                        OpenCallPause::Paused
                    } else {
                        OpenCallPause::Running
                    },
                })
            })
            .collect()
    }
}

/// Whether `delivery` is a state this outcome leaves a claimed stage in, so a report sent again
/// after its first copy was stored reads as done, not as a refused event.
fn is_left_by(outcome: ReminderOutcome, delivery: ReminderDelivery) -> bool {
    let state = delivery.kind();
    match outcome {
        ReminderOutcome::Accepted => state == ReminderDeliveryState::Delivered,
        ReminderOutcome::Unknown => state == ReminderDeliveryState::GaveUp,
        ReminderOutcome::Rejected => matches!(
            state,
            ReminderDeliveryState::RetryWaiting | ReminderDeliveryState::GaveUp
        ),
    }
}

fn delivery_of(row: &sqlx::postgres::PgRow) -> Result<ReminderDelivery> {
    let state: String = row.try_get("state")?;
    let retry_at: Option<OffsetDateTime> = row.try_get("retry_at")?;
    Ok(match state.parse::<ReminderDeliveryState>()? {
        ReminderDeliveryState::Claimed => ReminderDelivery::Claimed,
        ReminderDeliveryState::Delivered => ReminderDelivery::Delivered,
        ReminderDeliveryState::GaveUp => ReminderDelivery::GaveUp,
        ReminderDeliveryState::RetryWaiting => ReminderDelivery::RetryWaiting {
            retry_at: clock::from_db(
                retry_at.ok_or(Error::Corrupt { field: "retry_at" })?,
                "retry_at",
            )?,
        },
    })
}

async fn locked(
    connection: &mut PgConnection,
    occurrence_key: &OccurrenceKey,
    stage: ReminderStage,
) -> Result<Option<DeliveryRow>> {
    let row = sqlx::query(
        "SELECT state, attempts, retry_at, stage_closes_at FROM reminder_deliveries
         WHERE occurrence_key = $1 AND stage = $2 FOR UPDATE",
    )
    .bind(occurrence_key.as_str())
    .bind(stage.as_str())
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let attempts: i16 = row.try_get("attempts")?;
    let stage_closes_at: OffsetDateTime = row.try_get("stage_closes_at")?;
    Ok(Some(DeliveryRow {
        progress: DeliveryProgress {
            delivery: delivery_of(&row)?,
            attempts: u8::try_from(attempts).map_err(|_| Error::Corrupt { field: "attempts" })?,
        },
        stage_closes_at: clock::from_db(stage_closes_at, "stage_closes_at")?,
    }))
}

async fn prune(connection: &mut PgConnection, now: Timestamp) -> Result<()> {
    let oldest_kept = now
        .checked_sub(DELIVERY_RETENTION)
        .map_err(|_| Error::TimeRange { field: "now" })?;
    sqlx::query("DELETE FROM reminder_deliveries WHERE stage_closes_at < $1")
        .bind(clock::to_db(oldest_kept, "oldest_kept")?)
        .execute(&mut *connection)
        .await?;
    Ok(())
}

/// Two desktops may claim at once: the primary key lets one insert win.
async fn insert_first(
    connection: &mut PgConnection,
    occurrence_key: &OccurrenceKey,
    stage: ReminderStage,
    stage_closes_at: Timestamp,
) -> Result<ReminderClaim> {
    let first = DeliveryProgress::FIRST_CLAIM;
    let inserted = sqlx::query(
        "INSERT INTO reminder_deliveries (occurrence_key, stage, state, attempts, stage_closes_at)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (occurrence_key, stage) DO NOTHING",
    )
    .bind(occurrence_key.as_str())
    .bind(stage.as_str())
    .bind(first.delivery.kind().as_str())
    .bind(i16::from(first.attempts))
    .bind(clock::to_db(stage_closes_at, "stage_closes_at")?)
    .execute(&mut *connection)
    .await?;
    Ok(if inserted.rows_affected() == 1 {
        ReminderClaim::Claimed {
            attempts: first.attempts,
        }
    } else {
        ReminderClaim::AlreadyHeld
    })
}

async fn update(
    connection: &mut PgConnection,
    occurrence_key: &OccurrenceKey,
    stage: ReminderStage,
    next: &DeliveryProgress,
) -> Result<()> {
    let retry_at = match next.delivery {
        ReminderDelivery::RetryWaiting { retry_at } => Some(clock::to_db(retry_at, "retry_at")?),
        ReminderDelivery::Claimed | ReminderDelivery::Delivered | ReminderDelivery::GaveUp => None,
    };
    sqlx::query(
        "UPDATE reminder_deliveries
         SET state = $3, attempts = $4, retry_at = $5, updated_at = now()
         WHERE occurrence_key = $1 AND stage = $2",
    )
    .bind(occurrence_key.as_str())
    .bind(stage.as_str())
    .bind(next.delivery.kind().as_str())
    .bind(i16::from(next.attempts))
    .bind(retry_at)
    .execute(&mut *connection)
    .await?;
    Ok(())
}
