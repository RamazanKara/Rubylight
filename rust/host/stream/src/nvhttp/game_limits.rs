//! Limit the synced games advertised to a device without changing the host library.
use super::{App, Config, remote};
use butterpollo_session::library::SYNCED_BY;

const SOURCES: [(&str, &str); 10] = [
    ("steam", "library_limit_steam"),
    ("epic", "library_limit_epic"),
    ("battlenet", "library_limit_battlenet"),
    ("ea", "library_limit_ea"),
    ("ubisoft", "library_limit_ubisoft"),
    ("gog", "library_limit_gog"),
    ("microsoft", "library_limit_microsoft"),
    ("local", "library_limit_local"),
    ("rom", "library_limit_rom"),
    ("playnite", "library_limit_playnite"),
];

fn source(app: &App) -> Option<usize> {
    let field = |key: &str| app.extra.get(key)?.as_str();
    let name = match field(SYNCED_BY)? {
        "steam" => "steam",
        "playnite" => "playnite",
        "launcher" => field("launcher-source")?,
        _ => return None,
    };
    SOURCES.iter().position(|&(source, _)| source == name)
}

/// One selector per request. The caller checks permission first and bypasses
/// this for controls. Keep the host order and original indices of surviving apps.
pub(super) fn selector<'a>(
    apps: &'a [App],
    running: Option<u32>,
    config: &Config,
) -> impl FnMut(&remote::Entry) -> bool + 'a {
    let limit = |key| config.integer(key, 0).clamp(0, 10_000) as usize;
    let total = limit("library_limit_total");
    let limits = SOURCES.map(|(_, key)| limit(key));
    let unlimited = total == 0 && limits.iter().all(|&n| n == 0);
    let mut used = [0; SOURCES.len()];
    let mut count = 0;
    move |entry| {
        if unlimited || running == Some(entry.id) {
            return true;
        }
        let Some(app) = apps.get(entry.index) else {
            return true;
        };
        if app.id() != entry.id {
            return true;
        }
        let Some(i) = source(app) else {
            return true;
        };
        if (total != 0 && count >= total) || (limits[i] != 0 && used[i] >= limits[i]) {
            return false;
        }
        used[i] += 1;
        count += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn apply(
        entries: &mut Vec<remote::Entry>,
        apps: &[App],
        running: Option<u32>,
        config: &Config,
    ) {
        let mut keep = selector(apps, running, config);
        entries.retain(|entry| remote::identify(entry.id, &entry.uuid).is_some() || keep(entry));
    }

    #[test]
    fn restricted_lists_never_refill_from_the_host_or_share_counters() {
        let apps = [
            game(1, "steam", ""),
            game(2, "steam", ""),
            game(3, "steam", ""),
        ];
        let config = Config::parse("library_limit_total = 1").unwrap();
        let mut hidden = Vec::new();
        apply(&mut hidden, &apps, Some(1), &config);
        assert!(hidden.is_empty());

        let mut restricted = list(&apps);
        restricted.remove(0);
        apply(&mut restricted, &apps, Some(1), &config);
        assert_eq!(restricted.len(), 1);
        assert_eq!(restricted[0].id, 2);

        let mut other = list(&apps);
        apply(&mut other, &apps, None, &config);
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].id, 1);
    }

    fn game(id: u32, owner: &str, launcher: &str) -> App {
        let mut app = App::desktop();
        app.name = format!("Game {id}");
        app.computed_id = Some(id);
        app.extra.insert(SYNCED_BY.into(), json!(owner));
        app.extra.insert("launcher-source".into(), json!(launcher));
        app
    }

    fn list(apps: &[App]) -> Vec<remote::Entry> {
        apps.iter()
            .enumerate()
            .map(|(index, app)| remote::Entry {
                index,
                id: app.id(),
                title: app.name.clone(),
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn source_rejections_do_not_spend_total_or_renumber_apps() {
        let apps = [
            game(1, "steam", ""),
            game(2, "steam", ""),
            game(3, "launcher", "epic"),
            game(4, "playnite", ""),
            game(5, "launcher", "rom"),
            App::desktop(),
        ];
        let config = Config::parse("library_limit_steam = 1\nlibrary_limit_total = 2").unwrap();
        let mut entries = list(&apps);
        apply(&mut entries, &apps, Some(5), &config);
        let indices: Vec<_> = entries.iter().map(|e| e.index).collect();
        assert_eq!(indices, [0, 2, 4, 5]);
        let mut restored = list(&apps);
        apply(&mut restored, &apps, None, &Config::default());
        assert_eq!(restored.len(), apps.len());
    }

    #[test]
    fn built_ins_and_remote_controls_survive_a_full_steam_and_total_limit() {
        let steam: App = serde_json::from_value(json!({
            "name": "Steam Big Picture",
            "detached": ["steam://open/bigpicture"],
            "image-path": "steam.png"
        }))
        .unwrap();
        let apps = [
            game(1, "steam", ""),
            App::desktop(),
            steam,
            serde_json::from_value(json!({"name": "Virtual Display"})).unwrap(),
            game(2, "steam", ""),
        ];
        let project =
            || remote::project("tv", remote::Owner::None, None, true, list(&apps)).entries;
        let mut entries = project();
        // Preserve the host projection, including its existing Virtual Display policy.
        let expected: Vec<_> = entries.iter().filter(|e| e.id != 2).map(|e| e.id).collect();
        assert!(expected.contains(&apps[1].id()));
        assert!(expected.contains(&apps[2].id()));
        assert!(
            entries
                .iter()
                .any(|e| { remote::identify(e.id, &e.uuid) == Some(remote::Control::Input) })
        );
        for key in ["library_limit_steam", "library_limit_total"] {
            let config = Config::parse(&format!("{key} = 1")).unwrap();
            entries = project();
            apply(&mut entries, &apps, None, &config);
            assert_eq!(entries.iter().map(|e| e.id).collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn every_source_has_an_independent_limit() {
        for (name, key) in SOURCES {
            let owner = match name {
                "steam" | "playnite" => name,
                _ => "launcher",
            };
            let apps = [game(1, owner, name), game(2, owner, name)];
            let config = Config::parse(&format!("{key} = 1")).unwrap();
            let mut entries = list(&apps);
            apply(&mut entries, &apps, None, &config);
            assert_eq!(entries.len(), 1, "{name}");
            assert_eq!(entries[0].id, 1);
        }
    }

    #[test]
    fn controls_user_apps_and_unknown_sources_are_exempt() {
        let mut manual = game(3, "steam", "");
        manual.extra.remove(SYNCED_BY);
        manual.extra.insert("steam-managed".into(), json!("auto"));
        let apps = [
            game(1, "launcher", "rom"),
            game(2, "playnite", ""),
            manual,
            game(4, "launcher", "unknown"),
        ];
        let mut entries = list(&apps);
        entries.insert(
            0,
            remote::Entry {
                id: 2147483501,
                ..Default::default()
            },
        );
        entries.push(remote::Entry {
            id: 5,
            index: apps.len(),
            ..Default::default()
        });
        let config = Config::parse("library_limit_total = 1").unwrap();
        apply(&mut entries, &apps, None, &config);
        let ids: Vec<_> = entries.iter().map(|e| e.id).collect();
        assert_eq!(ids, [2147483501, 1, 3, 4, 5]);
    }
}

#[cfg(test)]
mod device_lists {
    use super::super::{Extension, State, applist};
    use super::Config;
    use crate::state::test_support::Fixture;
    use serde_json::json;

    async fn response_xml(f: &Fixture, der: &[u8]) -> String {
        let mut connection = f.connection(true);
        connection.certificate = Some(der.to_vec());
        let response = applist(State(f.host.clone()), Extension(connection)).await;
        let body = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        String::from_utf8(body.to_vec()).unwrap()
    }

    async fn refresh(f: &Fixture, der: &[u8]) -> Vec<String> {
        let xml = response_xml(f, der).await;
        assert!(xml.contains("status_code=\"200\""), "{xml}");
        xml.split("<App>")
            .skip(1)
            .map(|app| app.split_once("</App>").unwrap().0.to_owned())
            .collect()
    }

    #[tokio::test]
    async fn paired_refresh_preserves_indices_and_respects_zero_and_permissions() {
        let f = Fixture::new();
        let mut client = f.client(u32::MAX);
        let library = json!({"apps": [
            {"name":"First","synced-by":"steam"},
            {"name":"Second","synced-by":"steam"},
            {"name":"Third","synced-by":"playnite"},
            {"name":"Fourth","synced-by":"playnite"},
            {"name":"Manual"}
        ]});
        std::fs::write(&f.host.apps_path, library.to_string()).unwrap();
        let full = refresh(&f, &f.host.identity.der).await;
        for title in ["First", "Second", "Third", "Fourth", "Manual"] {
            assert!(
                full.iter()
                    .any(|entry| entry.contains(&format!("<AppTitle>{title}</AppTitle>"))),
                "{full:?}"
            );
        }
        let mut capped = full.clone();
        capped.retain(|entry| !entry.contains(">Second<") && !entry.contains(">Fourth<"));
        let limits = Config::parse("library_limit_steam = 1\nlibrary_limit_total = 2").unwrap();
        *f.host.config.write().unwrap() = limits.clone();
        assert_eq!(refresh(&f, &f.host.identity.der).await, capped);
        let second = butterpollo_crypto::crypto::Identity::from_pem(
            include_str!("../../../../core/crypto/testdata/test-client.pem").into(),
            include_str!("../../../../core/crypto/testdata/test-client.key").into(),
        )
        .unwrap();
        let mut other = client.clone();
        other.cert = second.certificate;
        other.uuid = "other-device".into();
        other.name = "Other".into();
        other
            .extra
            .insert("config_overrides".into(), json!({"library_limit_total":0}));
        f.host
            .paired
            .write()
            .unwrap()
            .add(&f.host.paired_path, other)
            .unwrap();
        // Zero clears only the total. Source limits remain host-wide.
        let mut source_only = full.clone();
        source_only.retain(|entry| !entry.contains(">Second<"));
        assert_eq!(refresh(&f, &second.der).await, source_only);
        assert_eq!(refresh(&f, &f.host.identity.der).await, capped);
        f.host
            .paired
            .write()
            .unwrap()
            .clients
            .iter_mut()
            .find(|c| c.uuid == "other-device")
            .unwrap()
            .extra
            .remove("config_overrides");
        assert_eq!(refresh(&f, &second.der).await, capped);
        *f.host.config.write().unwrap() = Config::default();
        assert_eq!(refresh(&f, &f.host.identity.der).await, full);

        for perm in [0, 1 << 25, 1 << 24] {
            client.perm = perm;
            if perm == 1 << 24 {
                client.extra.insert(
                    "invited_guest".into(),
                    json!({"until":u64::MAX,"permission":"view"}),
                );
            }
            *f.host
                .paired
                .write()
                .unwrap()
                .clients
                .iter_mut()
                .find(|c| c.uuid == client.uuid)
                .unwrap() = client.clone();
            *f.host.config.write().unwrap() = Config::default();
            if perm == 0 {
                let denied = response_xml(&f, &f.host.identity.der).await;
                assert!(denied.contains("status_code=\"401\"") && !denied.contains("<App>"));
                *f.host.config.write().unwrap() = limits.clone();
                assert_eq!(response_xml(&f, &f.host.identity.der).await, denied);
                continue;
            }
            let restricted = refresh(&f, &f.host.identity.der).await;
            assert!(restricted.iter().all(|entry| !entry.contains(">First<")));
            *f.host.config.write().unwrap() = limits.clone();
            assert_eq!(refresh(&f, &f.host.identity.der).await, restricted);
        }
    }
}
