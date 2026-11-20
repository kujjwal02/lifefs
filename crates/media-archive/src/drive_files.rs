//! Drive folders and file metadata: list with every page, find or create a folder, read one
//! file, delete one file or folder.

use serde::Deserialize;

use crate::drive::{DriveClient, METADATA_TIMEOUT, reply_error};
use crate::error::DriveError;

pub(crate) const FILES_URL: &str = "https://www.googleapis.com/drive/v3/files";
const FOLDER_MEDIA_TYPE: &str = "application/vnd.google-apps.folder";
pub(crate) const FILE_FIELDS: &str = "id,name,mimeType,size,sha256Checksum,trashed,parents";
const ROOT_FOLDER_ID: &str = "root";
/// The most Drive returns in one page of a file list.
const LIST_PAGE_SIZE: &str = "1000";

/// What Drive reports for one file.
#[derive(Debug, Clone)]
pub(crate) struct RemoteFile {
    pub id: String,
    pub name: String,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
    pub is_folder: bool,
    pub is_trashed: bool,
    pub parents: Vec<String>,
}

impl RemoteFile {
    /// Whether Drive holds `bytes` bytes with SHA-256 `sha256` (lowercase hex) in this file.
    pub fn has_content(&self, bytes: u64, sha256: &str) -> bool {
        !self.is_trashed && self.size_bytes == Some(bytes) && self.sha256.as_deref() == Some(sha256)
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
}

impl From<WireFile> for RemoteFile {
    fn from(wire: WireFile) -> Self {
        Self {
            id: wire.id,
            name: wire.name,
            size_bytes: wire.size.and_then(|size| size.parse().ok()),
            sha256: wire
                .sha256_checksum
                .map(|sha256| sha256.to_ascii_lowercase()),
            is_folder: wire.mime_type == FOLDER_MEDIA_TYPE,
            is_trashed: wire.trashed,
            parents: wire.parents,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileList {
    files: Vec<WireFile>,
    next_page_token: Option<String>,
}

impl DriveClient {
    /// The archive's root folder `<root_folder>` in My Drive, when it exists.
    pub(crate) async fn archive_root(&self) -> Result<Option<String>, DriveError> {
        self.folder(&self.root_folder, ROOT_FOLDER_ID).await
    }

    /// Finds `<root_folder>/<call_folder_name>` in My Drive, creating what is missing.
    pub(crate) async fn ensure_call_folder(
        &self,
        call_folder_name: &str,
    ) -> Result<String, DriveError> {
        let root = self
            .ensure_folder(&self.root_folder, ROOT_FOLDER_ID)
            .await?;
        self.ensure_folder(call_folder_name, &root).await
    }

    /// The oldest folder `name` inside `parent` that is not in the trash, created when there is
    /// none. Every run settles on the oldest, so a lost create reply makes no second home.
    pub(crate) async fn ensure_folder(
        &self,
        name: &str,
        parent: &str,
    ) -> Result<String, DriveError> {
        if let Some(folder) = self.folder(name, parent).await? {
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

    /// The oldest folder `name` inside `parent` that is not in the trash.
    pub(crate) async fn folder(
        &self,
        name: &str,
        parent: &str,
    ) -> Result<Option<String>, DriveError> {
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
    pub(crate) async fn children(&self, parent: &str) -> Result<Vec<RemoteFile>, DriveError> {
        let query = format!(
            "'{}' in parents and mimeType != '{FOLDER_MEDIA_TYPE}' and trashed = false",
            escape_query(parent),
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
            files.extend(page.files.into_iter().map(RemoteFile::from));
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
    pub(crate) async fn file(&self, id: &str) -> Result<RemoteFile, DriveError> {
        let url = file_url(id)?;
        let response = self
            .call("the file", |http| {
                http.get(&url)
                    .query(&[("fields", FILE_FIELDS)])
                    .timeout(METADATA_TIMEOUT)
            })
            .await?;
        read_file(response).await
    }

    /// Deletes file or folder `id` for good, a folder with every file in it. `false` when Drive
    /// no longer holds it.
    pub(crate) async fn delete(&self, id: &str) -> Result<bool, DriveError> {
        let url = file_url(id)?;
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

pub(crate) async fn read_file(response: reqwest::Response) -> Result<RemoteFile, DriveError> {
    let wire: WireFile = response.json().await.map_err(reply_error)?;
    Ok(wire.into())
}

/// The URL of Drive file `id`. A Drive id holds only letters, digits, `-` and `_`. Any other id
/// is refused, never rewritten: a rewritten id could name another real file.
pub(crate) fn file_url(id: &str) -> Result<String, DriveError> {
    let is_drive_id = !id.is_empty()
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'));
    if !is_drive_id {
        return Err(DriveError::Other {
            message: "a Drive file id holds only letters, digits, - and _".to_owned(),
        });
    }
    Ok(format!("{FILES_URL}/{id}"))
}

fn escape_query(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}
