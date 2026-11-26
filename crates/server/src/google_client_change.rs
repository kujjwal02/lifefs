//! What the server drops when the Google OAuth client changes: every token of the old client is
//! gone, so nothing may keep using what the old grants opened.

use std::sync::Arc;

use lifefs_google_accounts::SignIns;
use tokio::sync::watch;

use crate::drive_stream::DriveStream;

/// On each OAuth client change this server makes, stops a sign-in waiting on the old client and
/// ends every Drive stream: every token of the old client is gone. Runs while the server does.
pub(crate) async fn forget_on_client_change(
    mut changes: watch::Receiver<()>,
    sign_ins: Arc<SignIns>,
    drive_stream: Arc<DriveStream>,
) {
    while changes.changed().await.is_ok() {
        sign_ins.stop();
        drive_stream.forget_every_account();
    }
}
