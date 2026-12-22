//! Steam's account list with made-up accounts: one, two and five of them, a damaged file, and the
//! flags of the choice in both formats.
use super::*;

pub(super) const MIA: u64 = FIRST_ID + 1001;
pub(super) const DAD: u64 = FIRST_ID + 1002;

/// A row as Steam writes it.
pub(super) fn row(id: u64, login: &str, name: &str, remembered: bool, flags: &str) -> String {
    format!(
        "\t\"{id}\"\n\t{{\n\t\t\"AccountName\"\t\t\"{login}\"\n\t\t\"PersonaName\"\t\t\"{name}\"\n\t\t\"RememberPassword\"\t\t\"{}\"\n{flags}\t\t\"Timestamp\"\t\t\"1766000000\"\n\t}}\n",
        u8::from(remembered)
    )
}
pub(super) fn file(rows: &[String]) -> String {
    format!("\"users\"\n{{\n{}}}\n", rows.concat())
}
fn flag(name: &str, on: bool) -> String {
    format!("\t\t\"{name}\"\t\t\"{}\"\n", u8::from(on))
}
/// Dad is chosen, Mia is remembered too.
pub(super) fn two() -> String {
    file(&[
        row(MIA, "mia_login", "Mia", true, &flag("AutoLogin", false)),
        row(DAD, "dad_login", "Dad", true, &flag("AutoLogin", true)),
    ])
}

#[test]
fn one_two_and_five_accounts_are_listed_in_the_files_order() {
    let one = file(&[row(MIA, "mia_login", "Mia", true, "")]);
    let list = accounts(&one).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        (list[0].id, list[0].login.as_str(), list[0].name.as_str()),
        (MIA, "mia_login", "Mia")
    );
    assert!(list[0].remembered);

    let names: Vec<String> = accounts(&two())
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert_eq!(names, ["Mia", "Dad"]);

    let five: Vec<String> = (1..=5)
        .map(|n| {
            row(
                FIRST_ID + n,
                &format!("user{n}"),
                &format!("User {n}"),
                n != 3,
                "",
            )
        })
        .collect();
    let list = accounts(&file(&five)).unwrap();
    assert_eq!(
        list.iter().map(|a| number(a.id)).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    assert_eq!(
        list.iter().map(|a| a.remembered).collect::<Vec<_>>(),
        [true, true, false, true, true]
    );
    assert_eq!(accounts(&file(&[])).unwrap(), []);
}

#[test]
fn an_account_without_a_shown_name_goes_by_its_login_and_odd_characters_are_dropped() {
    let text = file(&[
        row(MIA, "mia_login", "", true, ""),
        row(DAD, "dad_login", "D\\\"a\\\\d\\n", true, ""),
        row(FIRST_ID + 9, "", "Nobody", true, ""),
    ]);
    let list = accounts(&text).unwrap();
    assert_eq!(
        list.len(),
        2,
        "an account without a login name can't be chosen"
    );
    assert_eq!(list[0].name, "mia_login");
    assert_eq!(list[1].name, "D\"a\\d");
}

#[test]
fn no_name_is_in_the_debug_text() {
    let text = format!("{:?}", accounts(&two()).unwrap());
    for name in ["Mia", "mia_login", "Dad", "dad_login", &MIA.to_string()] {
        assert!(!text.contains(name), "{name} in {text}");
    }
}

#[test]
fn a_damaged_file_is_refused_and_never_half_read() {
    let good = two();
    // Cut off anywhere before the last brace.
    let last = good.rfind('}').unwrap();
    for end in 0..=last {
        assert_eq!(accounts(&good[..end]), Err(Damaged), "cut at {end}");
        assert_eq!(
            choose(&good[..end], Some(MIA)),
            Err(Damaged),
            "cut at {end}"
        );
    }
    for bad in [
        "",
        "\0\0\0\0",
        "\"InstallConfigStore\"\n{\n}\n",
        "\"users\" { \"1\" \"2\" }",
        "\"users\" { } }",
        "users { }",
    ] {
        assert_eq!(accounts(bad), Err(Damaged), "{bad:?}");
    }
    // The same account twice: which one Steam would take is a guess.
    let twice = file(&[
        row(MIA, "mia_login", "Mia", true, ""),
        row(MIA, "other", "Other", true, ""),
    ]);
    assert_eq!(accounts(&twice), Err(Damaged));
}

#[test]
fn choosing_moves_only_the_flag_of_the_choice() {
    let text = two();
    let chosen = choose(&text, Some(MIA)).unwrap();
    assert_eq!(chosen.len(), text.len());
    let changed = text
        .bytes()
        .zip(chosen.bytes())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(changed, 2, "Mia's flag on, Dad's off");
    // The list says so too, and nothing else about anybody changed.
    let mut listed = accounts(&text).unwrap();
    for account in &mut listed {
        account.chosen = account.id == MIA;
    }
    assert!(accounts(&chosen).unwrap() == listed);
    // And back again: the file is what it was.
    assert_eq!(choose(&chosen, Some(DAD)).unwrap(), text);
    assert_eq!(choose(&text, Some(DAD)).unwrap(), text, "already chosen");
    let nobody = choose(&text, None).unwrap();
    assert!(!nobody.contains("\"AutoLogin\"\t\t\"1\""));
    assert_eq!(choose(&nobody, Some(DAD)).unwrap(), text);
    assert_eq!(
        choose(&text, Some(FIRST_ID + 77)),
        Err(Damaged),
        "not in the list"
    );
}

#[test]
fn earlier_clients_flags_and_windows_line_ends_are_kept() {
    let old =
        |recent: bool, allowed: bool| flag("MostRecent", recent) + &flag("AllowAutoLogin", allowed);
    let text = file(&[
        row(MIA, "mia_login", "Mia", true, &old(false, false)),
        row(DAD, "dad_login", "Dad", true, &old(true, true)),
    ])
    .replace('\n', "\r\n");
    let expected = file(&[
        row(MIA, "mia_login", "Mia", true, &old(true, true)),
        row(DAD, "dad_login", "Dad", true, &old(false, true)),
    ])
    .replace('\n', "\r\n");
    assert_eq!(choose(&text, Some(MIA)).unwrap(), expected);
}

#[test]
fn a_chosen_account_without_the_flag_gets_the_one_this_file_uses() {
    let text = file(&[
        row(MIA, "mia_login", "Mia", true, ""),
        row(DAD, "dad_login", "Dad", true, &flag("AutoLogin", true)),
    ]);
    let chosen = choose(&text, Some(MIA)).unwrap();
    let rows = rows(&chosen).unwrap();
    assert_eq!(rows[0].value("AutoLogin"), Some("1"));
    assert_eq!(rows[0].value("MostRecent"), None);
    assert_eq!(rows[1].value("AutoLogin"), Some("0"));
    // No flag anywhere: the registry value alone decides, and nothing is made up.
    let none = file(&[row(MIA, "mia_login", "Mia", true, "")]);
    assert_eq!(choose(&none, Some(MIA)).unwrap(), none);
}

#[test]
fn only_a_persons_steam_id_is_an_id() {
    assert_eq!(parse_id(&MIA.to_string()), Some(MIA));
    assert_eq!(parse_id(&format!(" {MIA} ")), Some(MIA));
    assert_eq!(number(MIA), 1001);
    let stored = setting(MIA);
    assert!(
        serde_json::from_str::<serde_json::Value>(&stored).is_err(),
        "no number"
    );
    for good in ["", NONE, " none ", &stored, &format!("\"{stored}\"")] {
        assert_eq!(check_setting(good), Ok(()), "{good}");
    }
    assert_eq!(parse_setting(&stored), Some(MIA));
    for bad in ["mia_login", "steam:1001", "steam:", &MIA.to_string()] {
        assert!(check_setting(bad).is_err(), "{bad}");
        assert_eq!(parse_setting(bad), None, "{bad}");
    }
    assert_eq!(parse_setting(NONE), None);
    for bad in [
        "",
        "1001",
        "mia_login",
        "-1",
        "76561197960265728",
        "99999999999999999999",
    ] {
        assert_eq!(parse_id(bad), None, "{bad}");
    }
}
