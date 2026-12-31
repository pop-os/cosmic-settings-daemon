use notify_rust::{Notification, Timeout, Urgency};
use std::time::Duration;

const TAINTED: &str = "/proc/sys/kernel/tainted";

const CAUSES: [(u64, &str); 3] = [
    (1 << 4, "a hardware error"),
    (1 << 5, "a bad memory page"),
    (1 << 7, "an internal error"),
];

pub async fn monitor() {
    let mut reported = 0;

    loop {
        let text = match std::fs::read_to_string(TAINTED) {
            Ok(text) => text,
            Err(err) => {
                log::error!("Failed to read {TAINTED}: {err}");
                return;
            }
        };

        let Ok(taint) = text.trim().parse::<u64>() else {
            log::error!("Failed to parse {TAINTED}: {text:?}");
            return;
        };

        if let Some(causes) = causes(taint & !reported)
            && Notification::new()
                .appname("")
                .summary("System Unstable")
                .body(&format!(
                    "The kernel reported {causes} and is no longer reliable. Save your work and restart."
                ))
                .icon("dialog-error-symbolic")
                .urgency(Urgency::Critical)
                .timeout(Timeout::Never)
                .show_async()
                .await
                .is_ok()
        {
            reported = taint;
        }

        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

fn causes(taint: u64) -> Option<String> {
    let causes = CAUSES
        .iter()
        .filter(|(bit, _)| taint & bit != 0)
        .map(|(_, cause)| *cause)
        .collect::<Vec<_>>();

    match causes.split_last()? {
        (last, []) => Some((*last).to_owned()),
        (last, rest) => Some(format!("{} and {last}", rest.join(", "))),
    }
}
