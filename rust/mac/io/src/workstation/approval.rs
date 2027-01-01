//! Consent for a Work grant, asked at the PC. Nothing asks here, so nothing is ever allowed.
use butterpollo_session::workstation::provider::approval::ApprovalRequest;

pub fn showing() -> bool {
    false
}
pub fn available() -> bool {
    false
}
/// Drops the request, which refuses it.
pub fn show(_request: ApprovalRequest) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "The second desktop isn't available on macOS yet",
    ))
}
