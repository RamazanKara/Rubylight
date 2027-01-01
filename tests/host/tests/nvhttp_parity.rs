//! Native API v1 and NVHTTP router parity integration tests.
#[path = "gamestream/http.rs"]
mod gamestream_http;
#[path = "nvhttp_parity/hdr_tests.rs"]
mod hdr_tests;
#[path = "nvhttp_parity/native_tests.rs"]
mod native_tests;
#[path = "nvhttp_parity/parity_tests.rs"]
mod parity_tests;
#[path = "../../../client/protocol/client/tests/gamestream/check.rs"]
mod snapshot;
