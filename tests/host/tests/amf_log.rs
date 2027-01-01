//! Keep AMF diagnostics useful in both products' support files.

#[path = "../../../client/protocol/windows/amf_log.rs"]
mod amf_log;

#[test]
fn amf_versions_survive_both_support_cleaners() {
    let line = amf_log::description(
        Some(std::path::Path::new(r"C:\Windows\System32\amfrt64.dll")),
        Some([32, 0, 32031, 5009]),
        Some((1 << 48) | (5 << 32) | (3 << 16)),
    );
    assert!(line.ends_with("file_version=v32.0.32031.5009 amf_version=v1.5.3.0"));
    let host = butterpollo_session::log_redact::Redactor::new().line(&line);
    let client = nightjar_core::report::redact::scrub(&line);
    assert_eq!((&host, &client), (&line, &line));
}
