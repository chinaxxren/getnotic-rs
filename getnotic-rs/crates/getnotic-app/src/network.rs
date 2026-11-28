use std::time::{Duration, Instant};

use getnotic_ai::network::HttpNotice;
use getnotic_platform::network::{PathSnapshot, path_snapshot};
use gpui_kit::{App, AppContext as _, Entity};

use crate::state::AppData;

pub fn start(data: Entity<AppData>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut path = PathNotice::default();
        let mut last_notice = None;
        loop {
            let snapshot = cx.background_spawn(async { path_snapshot() }).await;
            let notice = path.update(snapshot, Instant::now()).or_else(|| {
                getnotic_ai::network::recent_notice().map(|notice| match notice {
                    HttpNotice::Slow => "HTTP response is slow",
                    HttpNotice::Timeout => "HTTP request timed out",
                    HttpNotice::ConnectionFailed => "HTTP connection failed",
                })
            });
            cx.update(|cx| {
                if last_notice != notice {
                    last_notice = notice;
                    if let Some(notice) = notice {
                        data.update(cx, |data, cx| {
                            data.show_message(getnotic_i18n::tr(notice), cx);
                        });
                    }
                }
            });
            smol::Timer::after(Duration::from_secs(1)).await;
        }
    })
    .detach();
}

#[derive(Default)]
struct PathNotice {
    previous: Option<PathSnapshot>,
    change: Option<(Instant, &'static str)>,
}

impl PathNotice {
    fn update(&mut self, path: PathSnapshot, now: Instant) -> Option<&'static str> {
        if path.online.is_some() {
            if let Some(old) = self.previous
                && path.online == Some(true)
                && old != path
            {
                let message = if old.online == Some(false) {
                    "Network restored"
                } else {
                    "Network changed"
                };
                self.change = Some((now, message));
            }
            self.previous = Some(path);
        }
        if self.previous.is_some_and(|path| path.online == Some(false)) {
            return Some("Network offline");
        }
        self.change
            .filter(|(at, _)| now.duration_since(*at) < Duration::from_secs(5))
            .map(|(_, message)| message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_notices_work_without_a_transcription_session() {
        let mut monitor = PathNotice::default();
        let now = Instant::now();
        let connected = PathSnapshot {
            online: Some(true),
            #[cfg(target_os = "macos")]
            revision: 1,
            #[cfg(not(target_os = "macos"))]
            routes: [None; 2],
        };
        assert_eq!(monitor.update(connected, now), None);
        let mut switched = connected;
        #[cfg(target_os = "macos")]
        {
            switched.revision += 1;
        }
        #[cfg(not(target_os = "macos"))]
        {
            switched.routes[0] = Some(std::net::Ipv4Addr::new(192, 168, 1, 20).into());
        }
        assert_eq!(monitor.update(switched, now), Some("Network changed"));
        let offline = PathSnapshot {
            online: Some(false),
            ..switched
        };
        assert_eq!(monitor.update(offline, now), Some("Network offline"));
        assert_eq!(monitor.update(switched, now), Some("Network restored"));
        assert_eq!(monitor.update(switched, now + Duration::from_secs(5)), None);
    }
}
