//! The paired requests a Play connection carries. Everything else uses HTTPS.
#[derive(Debug, PartialEq, Eq)]
pub struct Route {
    pub method: &'static str,
    pub path: &'static str,
    pub request_limit: usize,
    pub reply_limit: usize,
}

const fn get(path: &'static str, reply_limit: usize) -> Route {
    Route {
        method: "GET",
        path,
        request_limit: 0,
        reply_limit,
    }
}

const fn change(method: &'static str, path: &'static str) -> Route {
    Route {
        method,
        path,
        request_limit: 256 << 10,
        reply_limit: 1 << 20,
    }
}

pub static ROUTES: &[Route] = &[
    get("/serverinfo", 1 << 20),
    get("/api/abr/capabilities", 1 << 20),
    get("/api/hardware-metrics", 1 << 20),
    get("/api/network-path", 1 << 20),
    get("/internet-play/v1", 1 << 20),
    get("/power-actions/v1", 1 << 20),
    change("POST", "/power-actions/v1/sleep"),
    get("/actions/clipboard", 1 << 20),
    change("POST", "/actions/clipboard"),
    get("/api/native/v1/capabilities", 1 << 20),
    get("/api/native/v1/library", 16 << 20),
    change("POST", "/api/native/v1/library/update"),
    get("/api/native/v1/session", 1 << 20),
    change("POST", "/api/native/v1/session/disconnect"),
    change("POST", "/api/native/v1/session/end"),
    change("POST", "/api/native/v1/session/auto-rate-check"),
    change("POST", "/api/native/v1/session/continue-here"),
    change("POST", "/api/native/v1/session/close-game"),
    change("POST", "/api/native/v1/session/restore-pc"),
    change("POST", "/api/native/v1/session/quit-game"),
    change("POST", "/api/native/v1/session/couch-menu"),
    get("/api/native/v1/session/suspend", 1 << 20),
    change("POST", "/api/native/v1/session/suspend"),
    change("POST", "/api/native/v1/session/resume"),
    get("/api/native/v1/session/curtain", 1 << 20),
    change("POST", "/api/native/v1/session/curtain/dismiss"),
    get("/api/native/v1/session/privacy-curtain", 1 << 20),
    change("POST", "/api/native/v1/session/privacy-curtain"),
    get("/api/native/v1/session/frame-generation", 1 << 20),
    change("POST", "/api/native/v1/session/frame-generation"),
    get("/api/native/v1/session/launch-monitors", 1 << 20),
    get("/api/native/v1/session/displays", 1 << 20),
    change("POST", "/api/native/v1/session/displays/switch"),
    get("/api/native/v1/radeon", 1 << 20),
    change("POST", "/api/native/v1/radeon/settings"),
    change("POST", "/api/native/v1/radeon/restore"),
    get("/api/native/v1/wake", 1 << 20),
    Route {
        method: "POST",
        path: "/api/native/v1/stream/timing",
        request_limit: 16384,
        reply_limit: 32768,
    },
    get("/api/native/v1/stream/doctor", 1 << 20),
    change("POST", "/api/native/v1/stream/doctor/apply"),
    get("/api/native/v1/wake/relay", 1 << 20),
    change("POST", "/api/native/v1/wake/relay/enroll"),
    get("/api/native/v1/audio", 1 << 20),
    change("POST", "/api/native/v1/audio/settings"),
    get("/api/native/v1/audio/party", 1 << 20),
    change("POST", "/api/native/v1/audio/party"),
    get("/api/native/v1/power", 1 << 20),
    change("POST", "/api/native/v1/power/restart"),
    change("POST", "/api/native/v1/power/shutdown"),
    change("POST", "/api/native/v1/power/hibernate"),
    get("/api/native/v1/update", 1 << 20),
    change("POST", "/api/native/v1/update/install"),
    get("/api/native/v1/pairing/requests", 1 << 20),
    change("POST", "/api/native/v1/pairing/approve"),
    change("POST", "/api/native/v1/pairing/deny"),
    get("/api/native/v1/session/guests", 1 << 20),
    change("POST", "/api/native/v1/session/guests/approve"),
    change("POST", "/api/native/v1/session/guests/deny"),
    change("POST", "/api/native/v1/session/guests/kick"),
    change("POST", "/api/native/v1/session/guests/revoke"),
    change("POST", "/api/native/v1/session/guests/permission"),
    change("POST", "/api/native/v1/session/guests/keyboard-mouse"),
    get("/api/native/v1/session/guests/invites", 1 << 20),
    change("POST", "/api/native/v1/session/guests/invites"),
    change("POST", "/api/native/v1/session/guests/invites/revoke"),
    get("/api/native/v1/coop", 1 << 20),
    change("POST", "/api/native/v1/coop/join"),
    change("POST", "/api/native/v1/workstation/workspaces"),
    get("/api/native/v1/workstation/status", 1 << 20),
    change("POST", "/api/native/v1/workstation/session"),
    change("POST", "/api/native/v1/workstation/viewers"),
    change("POST", "/api/native/v1/workstation/displays"),
    change("POST", "/api/native/v1/workstation/apps"),
    change("POST", "/api/native/v1/workstation/files"),
    change("POST", "/api/native/v1/workstation/manage"),
    change("POST", "/api/native/v1/workstation/browser"),
    get("/api/native/v1/workstation/agent", 1 << 20),
    change("POST", "/api/native/v1/workstation/agent"),
    get("/api/native/v1/hub/snapshot", 8 << 20),
    change("PUT", "/api/native/v1/hub/profiles/{id}"),
    change("DELETE", "/api/native/v1/hub/profiles/{id}"),
    get("/api/native/v1/usb/setup", 1 << 20),
    change("POST", "/api/native/v1/usb/setup"),
    change("POST", "/api/native/v1/usb/attach"),
    get("/api/native/v1/dvr", 1 << 20),
    change("POST", "/api/native/v1/dvr/clip"),
    change("POST", "/api/native/v1/dvr/record"),
    get("/api/native/v1/dvr/clips", 1 << 20),
    change("DELETE", "/api/native/v1/dvr/clips/{id}"),
    get("/api/native/v1/folders", 1 << 20),
];

/// Nightjar builds targets without the leading slash. ROUTE requires it.
pub fn lookup(method: &str, target: &str) -> Option<&'static Route> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = path.strip_prefix('/').unwrap_or(path);
    if path == "actions/clipboard" {
        // Only the text form, with no second or encoded type that an HTTP
        // query decoder could interpret differently.
        let mut fields = query.split('&');
        if fields.next() != Some("type=text")
            || !fields.all(|field| {
                matches!(
                    field.split_once('='),
                    Some(("uniqueid" | "uuid" | "rlSecondScreen", _))
                )
            })
        {
            return None;
        }
    }
    ROUTES.iter().find(|r| {
        if r.method != method {
            return false;
        }
        let pattern = &r.path[1..];
        if let Some((prefix, _)) = pattern.split_once('{') {
            return path.strip_prefix(prefix).is_some_and(|id| {
                !matches!(id, "" | "." | "..")
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.~".contains(&c))
            });
        }
        pattern == path
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_methods_paths_and_budgets() {
        for route in ROUTES {
            let path = route.path.replace("{id}", "test").replace("{app_id}", "1");
            let target = format!("{path}?type=text&rlSecondScreen=1");
            for target in [target.as_str(), &target[1..]] {
                assert!(core::ptr::eq(route, lookup(route.method, target).unwrap()));
            }
            assert!(route.request_limit <= 256 << 10);
            assert!(route.reply_limit <= 16 << 20);
        }
        for path in [
            "/api/native/v1/files",
            "/api/native/v1/files/content",
            "/api/native/v1/folders/one/entries",
            "/api/native/v1/folders/one/content",
            "/api/native/v1/dvr/clips/one/content",
            "/actions/clipboard?type=png",
            "/actions/clipboard?type=text&type=png",
            "/actions/clipboard?type=text&%74ype=png",
            "/api/native/v1/hub/profiles/a/b",
            "/api/native/v1/hub/profiles/a%2Fb",
            "//serverinfo",
            "/launch",
            "/api/abr",
        ] {
            for verb in ["GET", "POST", "PUT", "DELETE"] {
                assert_eq!(lookup(verb, path), None, "{verb} {path}");
            }
        }
        assert!(lookup("POST", "/serverinfo").is_none());
        assert!(lookup("POST", "/api/native/v1/dvr").is_none());
        assert!(lookup("POST", "/api/native/v1/folders").is_none());
        assert!(lookup("GET", "/api/native/v1/dvr/clips/one").is_none());
    }
}
