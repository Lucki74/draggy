//! Web policy, search and connectivity.
//! Network I/O goes through `http::HttpClient`, so tests run on canned responses.
//!
//! # Not ported
//!
//! - Page scripts and the readiness wait. Scraped pages are parsed as received. The native shells will supply a rendered page later.
//! - Lone-surrogate and out-of-range-number JSON that `JSON.parse` accepts.
//! - Permissions the native shell must enforce: media from the app window, and clipboard-sanitized-write from app pages only.

pub mod connectivity;
pub mod html;
pub mod http;
pub mod oa_rescue;
pub mod page;
pub mod policy;
pub mod proxy;
pub mod public_net;
pub mod readable;
pub mod search;
pub mod sources;
pub mod tls;
