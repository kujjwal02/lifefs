//! Drive folders and file metadata: list with every page, find or create a folder, read one
//! file, delete one file or folder.

use lifefs_core::{DriveFileId, Sha256Hex};
use serde::Deserialize;

use crate::drive::{DriveClient, METADATA_TIMEOUT, reply_error};
use crate::error::DriveError;

pub(crate) const FILES_URL: &str = "https://www.googleapis.com/drive/v3/files";
const FOLDER_MEDIA_TYPE: &str = "application/vnd.google-apps.folder";
pub(crate) const FILE_FIELDS: &str =
    "id,name,mimeType,size,sha256Checksum,trashed,parents,appProperties";
/// The app properties a stem's FLAC carries: the size and SHA-256 of the WAV it decodes to.
/// Drive shows app properties only to the OAuth client that wrote them.
pub(crate) const SOURCE_BYTES_PROPERTY: &str = "lifefsSourceBytes";
pub(crate) const SOURCE_SHA256_PROPERTY: &str = "lifefsSourceSha256";
const ROOT_FOLDER_ID: &str = "root";
/// The most Drive returns in one page of a file list.
const LIST_PAGE_SIZE: &str = "1000";

/// What Drive reports for one file.
#[derive(Debug, Clone)]
pub(crate) struct RemoteFile {
    pub id: DriveFileId,
    pub name: String,
    pub size_bytes: Option<u64>,
    pub sha256: Option<Sha256Hex>,
    pub is_folder: bool,
    pub is_trashed: bool,
    pub parents: Vec<DriveFileId>,
    /// For a stem's FLAC, the size and SHA-256 of the WAV the archive run decoded it to.
    pub flac_of: Option<(u64, Sha256Hex)>,
}

impl RemoteFile {
    /// Whether the archive run wrote this file as the FLAC of a stem with `bytes` bytes and
    /// SHA-256 `sha256`. It reads what the run wrote beside the file, not the file's bytes, so
    /// it finds a file to play and proves no copy.
    pub fn is_flac_of(&self, bytes: u64, sha256: &Sha256Hex) -> bool {
        !self.is_trashed
            && self
                .flac_of
                .as_ref()
                .is_some_and(|(source_bytes, source_sha256)| {
                    *source_bytes == bytes && source_sha256 == sha256
                })
    }

    /// Whether Drive holds `bytes` bytes with SHA-256 `sha256` in this file.
    pub fn has_content(&self, bytes: u64, sha256: &Sha256Hex) -> bool {
        !self.is_trashed && self.size_bytes == Some(bytes) && self.sha256.as_ref() == Some(sha256)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireFile {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    mime_type: String,
    /// Drive sends the size as a decimal string.
    size: Option<String>,
    sha256_checksum: Option<String>,
    #[serde(default)]
    trashed: bool,
    #[serde(default)]
    parents: Vec<String>,
    #[serde(default)]
    app_properties: std::collections::BTreeMap<String, String>,
}

impl TryFrom<WireFile> for RemoteFile {
    type Error = DriveError;

    fn try_from(wire: WireFile) -> Result<Self, Self::Error> {
        let sha256 = wire
            .sha256_checksum
            .map(|sha256| Sha256Hex::parse(&sha256))
            .transpose()
            .map_err(|_| DriveError::MalformedReply { field: "SHA-256" })?;
        let parents = wire
            .parents
            .iter()
            .map(|parent| drive_file_id(parent))
            .collect::<Result<_, _>>()?;
        // Properties that do not read name no stem: the file then counts as no FLAC copy.
        let flac_of = flac_stamp(&wire.app_properties);
        Ok(Self {
            flac_of,
            id: drive_file_id(&wire.id)?,
            name: wire.name,
            size_bytes: wire.size.and_then(|size| size.parse().ok()),
            sha256,
            is_folder: wire.mime_type == FOLDER_MEDIA_TYPE,
            is_trashed: wire.trashed,
            parents,
        })
    }
}

/// The size and SHA-256 of the WAV a FLAC decodes to, from the app properties the archive run
/// wrote. A property that is there but does not parse is logged: it points at a foreign writer
/// or a format change, and the file would otherwise just fail to match.
fn flac_stamp(
    app_properties: &std::collections::BTreeMap<String, String>,
) -> Option<(u64, Sha256Hex)> {
    let bytes = app_properties
        .get(SOURCE_BYTES_PROPERTY)
        .map(|bytes| bytes.parse::<u64>());
    let sha256 = app_properties
        .get(SOURCE_SHA256_PROPERTY)
        .map(|sha256| Sha256Hex::parse(sha256));
    match (bytes, sha256) {
        (Some(Ok(bytes)), Some(Ok(sha256))) => Some((bytes, sha256)),
        (Some(Err(_)), _) | (_, Some(Err(_))) => {
            tracing::debug!(
                error.kind = "archive.drive_property_unreadable",
                "a Drive file's source app property does not parse; it counts as no FLAC copy"
            );
            None
        }
        (None, _) | (_, None) => None,
    }
}

fn drive_file_id(raw: &str) -> Result<DriveFileId, DriveError> {
    DriveFileId::parse(raw).map_err(|_| DriveError::MalformedReply { field: "file id" })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileList {
    files: Vec<WireFile>,
    next_page_token: Option<String>,
}

/// The archive's folders and deletes: only a client that writes the archive has them.
impl DriveClient {
    /// The archive's root folder `<root_folder>` in My Drive, when it exists.
    pub(crate) async fn archive_root(&self) -> Result<Option<DriveFileId>, DriveError> {
        self.find_folder(self.root.name(), ROOT_FOLDER_ID).await
    }

    /// Finds `<root_folder>/<call_folder_name>` in My Drive, creating what is missing.
    pub(crate) async fn ensure_call_folder(
        &self,
        call_folder_name: &str,
    ) -> Result<DriveFileId, DriveError> {
        let root = self.ensure_archive_root().await?;
        self.ensure_folder(call_folder_name, &root).await
    }

    /// The archive's root folder `<root_folder>` in My Drive, created when it is missing.
    pub(crate) async fn ensure_archive_root(&self) -> Result<DriveFileId, DriveError> {
        self.find_or_make_folder(self.root.name(), ROOT_FOLDER_ID)
            .await
    }

    /// The oldest folder `name` inside `parent` that is not in the trash, created when there is
    /// none.
    pub(crate) async fn ensure_folder(
        &self,
        name: &str,
        parent: &DriveFileId,
    ) -> Result<DriveFileId, DriveError> {
        self.find_or_make_folder(name, parent.as_str()).await
    }

    /// Every run settles on the oldest folder, so a lost create reply makes no second home.
    /// `parent` is a [`DriveFileId`] or Drive's `root` alias, which names no file of its own.
    async fn find_or_make_folder(
        &self,
        name: &str,
        parent: &str,
    ) -> Result<DriveFileId, DriveError> {
        if let Some(folder) = self.find_folder(name, parent).await? {
            return Ok(folder);
        }
        let metadata = serde_json::json!({
            "name": name,
            "mimeType": FOLDER_MEDIA_TYPE,
            "parents": [parent],
        });
        let response = self
            .call("the parent folder", |http| {
                http.post(FILES_URL)
                    .query(&[("fields", FILE_FIELDS)])
                    .timeout(METADATA_TIMEOUT)
                    .json(&metadata)
            })
            .await?;
        Ok(read_file(response).await?.id)
    }

    /// Deletes file or folder `id` for good, a folder with every file in it. `false` when Drive
    /// no longer holds it.
    pub(crate) async fn delete(&self, id: &DriveFileId) -> Result<bool, DriveError> {
        let url = file_url(id);
        match self
            .call("the file", |http| {
                http.delete(&url).timeout(METADATA_TIMEOUT)
            })
            .await
        {
            Ok(_deleted) => Ok(true),
            Err(DriveError::NotFound { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Reads, which every client has.
impl<Root> DriveClient<Root> {
    /// The oldest folder `name` inside `parent` that is not in the trash.
    pub(crate) async fn folder(
        &self,
        name: &str,
        parent: &DriveFileId,
    ) -> Result<Option<DriveFileId>, DriveError> {
        self.find_folder(name, parent.as_str()).await
    }

    /// `parent` is a [`DriveFileId`] or Drive's `root` alias.
    async fn find_folder(
        &self,
        name: &str,
        parent: &str,
    ) -> Result<Option<DriveFileId>, DriveError> {
        let query = format!(
            "name = '{}' and '{}' in parents and mimeType = '{FOLDER_MEDIA_TYPE}' and trashed = false",
            escape_query(name),
            escape_query(parent),
        );
        Ok(self
            .list(&query)
            .await?
            .into_iter()
            .next()
            .map(|folder| folder.id))
    }

    /// Every file in `parent` that is not in the trash and is no folder, oldest first.
    pub(crate) async fn children(
        &self,
        parent: &DriveFileId,
    ) -> Result<Vec<RemoteFile>, DriveError> {
        let query = format!(
            "'{}' in parents and mimeType != '{FOLDER_MEDIA_TYPE}' and trashed = false",
            escape_query(parent.as_str()),
        );
        self.list(&query).await
    }

    /// Every file that matches `query`, oldest first, across every page.
    async fn list(&self, query: &str) -> Result<Vec<RemoteFile>, DriveError> {
        let fields = format!("nextPageToken,files({FILE_FIELDS})");
        let mut files = Vec::new();
        let mut page_token: Option<String> = None;
        let mut page_tokens_seen = std::collections::BTreeSet::new();
        loop {
            let response = self
                .call("the parent folder", |http| {
                    let mut params = vec![
                        ("q", query),
                        ("spaces", "drive"),
                        ("fields", fields.as_str()),
                        ("orderBy", "createdTime"),
                        ("pageSize", LIST_PAGE_SIZE),
                    ];
                    if let Some(token) = page_token.as_deref() {
                        params.push(("pageToken", token));
                    }
                    http.get(FILES_URL).timeout(METADATA_TIMEOUT).query(&params)
                })
                .await?;
            let page: FileList = response.json().await.map_err(reply_error)?;
            for wire in page.files {
                files.push(RemoteFile::try_from(wire)?);
            }
            match page.next_page_token {
                // A token Drive sent before would list the same pages again, with no end.
                Some(next) if page_tokens_seen.contains(&next) => {
                    return Err(DriveError::Other {
                        message: "Drive repeated a page token while listing a folder".to_owned(),
                    });
                }
                Some(next) => {
                    page_tokens_seen.insert(next.clone());
                    page_token = Some(next);
                }
                None => return Ok(files),
            }
        }
    }

    /// The metadata Drive holds now for file `id`.
    pub(crate) async fn file(&self, id: &DriveFileId) -> Result<RemoteFile, DriveError> {
        let url = file_url(id);
        let response = self
            .call("the file", |http| {
                http.get(&url)
                    .query(&[("fields", FILE_FIELDS)])
                    .timeout(METADATA_TIMEOUT)
            })
            .await?;
        read_file(response).await
    }
}

pub(crate) async fn read_file(response: reqwest::Response) -> Result<RemoteFile, DriveError> {
    let wire: WireFile = response.json().await.map_err(reply_error)?;
    RemoteFile::try_from(wire)
}

/// [`DriveFileId`] holds only URL-safe characters, so the id goes into the path as it is.
pub(crate) fn file_url(id: &DriveFileId) -> String {
    format!("{FILES_URL}/{id}")
}

fn escape_query(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}
