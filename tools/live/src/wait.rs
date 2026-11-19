//! The one wait loop of the kit. Every wait has a limit, and a timeout names what it waited for.

use std::future::Future;
use std::time::Duration;

use anyhow::bail;
use tokio::time::Instant;

const PROBE_INTERVAL: Duration = Duration::from_millis(200);

/// Calls `probe` every 200 ms until it returns `Some`, for at most `limit`. A probe error ends the
/// wait at once: it means the thing waited for cannot arrive, such as a process that exited.
///
/// # Errors
/// The probe's error, or a timeout that names `what` and the limit.
pub async fn until<T, Probe, Fut>(
    what: &str,
    limit: Duration,
    mut probe: Probe,
) -> anyhow::Result<T>
where
    Probe: FnMut() -> Fut,
    Fut: Future<Output = anyhow::Result<Option<T>>>,
{
    let deadline = Instant::now() + limit;
    loop {
        if let Some(found) = probe().await? {
            return Ok(found);
        }
        if Instant::now() >= deadline {
            bail!("gave up after {} s waiting for {what}", limit.as_secs());
        }
        tokio::time::sleep(PROBE_INTERVAL).await;
    }
}
