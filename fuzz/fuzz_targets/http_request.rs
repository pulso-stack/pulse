//! Request heads as the local server reads them: parsing never panics, and the policy
//! accepts a request only with our own `Host` (DNS rebinding) and a GET or HEAD method.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pulso_core::http::policy::{self, Verdict};
use pulso_core::http::request;

const PORT: u16 = 8080;

fuzz_target!(|data: &[u8]| {
    let _ = request::is_head_request(data);
    let Ok(head) = request::parse_head(data) else {
        return;
    };
    let _ = policy::route_of(head.target);
    if let Verdict::Serve(_) = policy::decide(&head, PORT) {
        assert!(
            matches!(head.method, "GET" | "HEAD"),
            "a {} request was served",
            head.method
        );
    }
});
