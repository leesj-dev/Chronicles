//! Keeps the price list of a long-running server current.

use std::{
    future::Future,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::task::JoinHandle;
use usage_core::tokscale_core::pricing::PricingService;

/// How long tokscale-core treats a downloaded price list as fresh.
const MAX_AGE: Duration = Duration::from_secs(3600);

/// The files `PricingService::refresh` saves in the engine cache.
const SAVED: [&str; 3] = [
    "pricing-litellm.json",
    "pricing-openrouter.json",
    "pricing-models-dev.json",
];

/// The price list for the next scan. tokscale-core loads its own list once
/// per process, which would miss models published while the server runs.
pub struct Prices(Hourly<Arc<PricingService>>);

impl Default for Prices {
    fn default() -> Self {
        Self(Hourly::new())
    }
}

impl Prices {
    /// `None` leaves the choice to tokscale-core. Only call this online.
    pub async fn current(&mut self) -> Option<Arc<PricingService>> {
        self.0.get(SystemTime::now(), saved_at(), load).await
    }
}

/// When the oldest saved list was downloaded; `None` if one is missing.
fn saved_at() -> Option<SystemTime> {
    let directory = usage_core::tokscale_core::paths::get_cache_dir();
    SAVED
        .iter()
        .map(|file| directory.join(file).metadata()?.modified())
        .collect::<std::io::Result<Vec<_>>>()
        .ok()?
        .into_iter()
        .min()
}

async fn load(download: bool) -> Option<Arc<PricingService>> {
    if download {
        // A source that fails keeps its saved list, which is read below.
        let _ = PricingService::refresh().await;
    }
    let prices = tokio::task::spawn_blocking(PricingService::load_cached_any_age)
        .await
        .ok()?
        .map(Arc::new);
    crate::memory::release();
    prices
}

/// A value that is downloaded again once it is an hour old.
struct Hourly<T> {
    value: Option<T>,
    /// When the value was last downloaded, or a download was last tried.
    checked: Option<SystemTime>,
    pending: Option<JoinHandle<Option<T>>>,
}

impl<T: Clone + Send + 'static> Hourly<T> {
    fn new() -> Self {
        Self {
            value: None,
            checked: None,
            pending: None,
        }
    }

    /// `saved` is when the copy on disk was downloaded. `load(true)` downloads
    /// before reading that copy and `load(false)` only reads it. Only the
    /// first call waits for a download; later ones keep the previous value
    /// until a background download has finished.
    async fn get<F, Fut>(
        &mut self,
        now: SystemTime,
        saved: Option<SystemTime>,
        load: F,
    ) -> Option<T>
    where
        F: FnOnce(bool) -> Fut,
        Fut: Future<Output = Option<T>> + Send + 'static,
    {
        if let Some(task) = self.pending.take_if(|task| task.is_finished()) {
            self.value = task.await.ok().flatten().or(self.value.take());
        }
        // A time in the future means the clock moved, so it is not recent.
        let recent = |time: SystemTime| now.duration_since(time).is_ok_and(|age| age < MAX_AGE);
        match self.checked {
            None => {
                let saved = saved.filter(|time| recent(*time));
                self.value = load(saved.is_none()).await;
                self.checked = saved.or(Some(now));
            }
            Some(checked) if !recent(checked) && self.pending.is_none() => {
                self.checked = Some(now);
                self.pending = Some(tokio::spawn(load(true)));
            }
            Some(_) => {}
        }
        self.value.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{Arc, Mutex},
        time::UNIX_EPOCH,
    };
    use tokio::sync::Notify;

    const START: Duration = Duration::from_secs(1_800_000_000);

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + START + Duration::from_secs(seconds)
    }

    /// A loader that records whether it was asked to download.
    #[derive(Clone, Default)]
    struct Source {
        calls: Arc<Mutex<Vec<bool>>>,
    }

    impl Source {
        fn load(
            &self,
            result: Option<u32>,
        ) -> impl FnOnce(bool) -> std::future::Ready<Option<u32>> {
            let calls = self.calls.clone();
            move |download| {
                calls.lock().unwrap().push(download);
                std::future::ready(result)
            }
        }

        fn calls(&self) -> Vec<bool> {
            self.calls.lock().unwrap().clone()
        }
    }

    async fn settle(hourly: &Hourly<u32>) {
        while hourly
            .pending
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            tokio::task::yield_now().await;
        }
    }

    fn run(test: impl Future<Output = ()>) {
        tokio::runtime::Runtime::new().unwrap().block_on(test);
    }

    #[test]
    fn a_recent_copy_is_read_without_downloading() {
        run(async {
            let (mut hourly, source) = (Hourly::new(), Source::default());
            let value = hourly.get(at(600), Some(at(0)), source.load(Some(1))).await;
            assert_eq!(value, Some(1));
            let value = hourly.get(at(3599), None, source.load(Some(2))).await;
            assert_eq!(value, Some(1));
            assert_eq!(source.calls(), [false]);
        });
    }

    #[test]
    fn the_first_call_waits_when_the_copy_is_old_or_missing() {
        run(async {
            for saved in [Some(at(0)), None] {
                let (mut hourly, source) = (Hourly::new(), Source::default());
                let value = hourly.get(at(3600), saved, source.load(Some(1))).await;
                assert_eq!(value, Some(1));
                assert_eq!(source.calls(), [true]);
            }
        });
    }

    #[test]
    fn an_hour_later_the_download_runs_in_the_background() {
        run(async {
            let (mut hourly, source) = (Hourly::new(), Source::default());
            hourly.get(at(600), Some(at(0)), source.load(Some(1))).await;
            // The hour counts from the download, not from the first read.
            let value = hourly.get(at(3600), None, source.load(Some(2))).await;
            assert_eq!(value, Some(1));
            settle(&hourly).await;
            assert_eq!(source.calls(), [false, true]);
            let value = hourly.get(at(3601), None, source.load(Some(3))).await;
            assert_eq!(value, Some(2));
            assert_eq!(source.calls(), [false, true]);
        });
    }

    #[test]
    fn a_failed_download_keeps_the_value_and_waits_another_hour() {
        run(async {
            let (mut hourly, source) = (Hourly::new(), Source::default());
            hourly.get(at(0), Some(at(0)), source.load(Some(1))).await;
            hourly.get(at(3600), None, source.load(None)).await;
            settle(&hourly).await;
            let value = hourly.get(at(7199), None, source.load(Some(2))).await;
            assert_eq!(value, Some(1));
            assert_eq!(source.calls(), [false, true]);
            hourly.get(at(7200), None, source.load(Some(2))).await;
            settle(&hourly).await;
            let value = hourly.get(at(7201), None, source.load(Some(3))).await;
            assert_eq!(value, Some(2));
        });
    }

    #[test]
    fn only_one_download_runs_at_a_time() {
        run(async {
            let mut hourly = Hourly::new();
            let source = Source::default();
            hourly.get(at(0), Some(at(0)), source.load(Some(1))).await;
            let release = Arc::new(Notify::new());
            let blocked = release.clone();
            hourly
                .get(at(3600), None, |_| async move {
                    blocked.notified().await;
                    Some(2)
                })
                .await;
            let value = hourly.get(at(9000), None, source.load(Some(3))).await;
            assert_eq!(value, Some(1));
            assert_eq!(source.calls(), [false]);
            release.notify_one();
            settle(&hourly).await;
            let value = hourly.get(at(9001), None, source.load(Some(3))).await;
            assert_eq!(value, Some(2));
        });
    }
}
