// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The page of an operator console a refused form goes back to.
//!
//! A console redirects a refused form back to the page the request's
//! `Referer` names, and answers every page with `Referrer-Policy:
//! no-referrer`, so its browser sends none. The console's script names the
//! page each visit leaves in the [`CONSOLE_PAGE`] header instead, and
//! [`referer`] makes it the request's `Referer`. Without it the console
//! falls back on the last page its session saw, which can be a page of
//! another tab.
//!
//! No specification governs the header: our own design.

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use http::header::REFERER;
use http::{HeaderMap, HeaderName, HeaderValue};
use url::Url;

/// The request header in which a console's script names the page a visit
/// leaves, as the path and the query of its address.
pub const CONSOLE_PAGE: HeaderName = HeaderName::from_static("console-page");

/// The middleware: makes the page [`CONSOLE_PAGE`] names the request's `Referer`.
///
/// Only one path of the console's own is taken. An address that names a
/// scheme or a host, a value that is no address and a repeated header are
/// ignored, and the request keeps the `Referer` it came with. The header is
/// removed from the request either way, and the `Referer` it becomes is
/// marked sensitive ([`HeaderValue::set_sensitive`]), because a path can
/// name a record.
///
/// Mount it with `axum::middleware::from_fn(console_page::referer)`, inside
/// [`same_origin::only`](crate::same_origin::only), which reads the
/// `Referer` the browser sent.
pub async fn referer(mut request: Request, next: Next) -> Response {
    let page = named(request.headers());
    let headers = request.headers_mut();
    headers.remove(CONSOLE_PAGE);
    if let Some(page) = page {
        headers.insert(REFERER, page);
    }
    next.run(request).await
}

/// The page `headers` name, when it is one path of the console's own.
fn named(headers: &HeaderMap) -> Option<HeaderValue> {
    let mut sent = headers.get_all(CONSOLE_PAGE).iter();
    let (Some(page), None) = (sent.next(), sent.next()) else {
        return None;
    };
    // NOTE: WHATWG URL §4.4: `//host` and `/\host` name another host and a tab is dropped, so
    // the address is parsed as a browser parses it and its host compared.
    let page = page.to_str().ok().filter(|page| page.starts_with('/'))?;
    let base = Url::parse("http://console.invalid").ok()?;
    let page = base
        .join(page)
        .ok()
        .filter(|page| page.origin() == base.origin())?;
    let query = page.query().map_or_default(|query| format!("?{query}"));
    // NOTE: RFC 9110 §10.1.3: a `Referer` may be a partial URI, which carries no fragment.
    let mut referer = HeaderValue::try_from(format!("{}{query}", page.path())).ok()?;
    referer.set_sensitive(true);
    Some(referer)
}

#[cfg(test)]
mod tests {
    use http::header::REFERER;
    use http::{HeaderMap, HeaderValue};

    use super::{CONSOLE_PAGE, named};

    fn naming(page: &'static str) -> HeaderMap {
        HeaderMap::from_iter([(CONSOLE_PAGE, HeaderValue::from_static(page))])
    }

    fn taken(page: &'static str) -> Option<String> {
        named(&naming(page)).map(|page| page.to_str().expect("ASCII").to_owned())
    }

    #[test]
    fn a_page_of_the_console_is_taken_with_its_query() {
        for page in [
            "/",
            "/mappings/42/edit",
            "/mappings?search=a%20b&page=2",
            "/a//b",
        ] {
            assert_eq!(Some(page), taken(page).as_deref());
        }
    }

    #[test]
    fn a_fragment_is_left_out() {
        assert_eq!(Some("/mappings?x=1"), taken("/mappings?x=1#row").as_deref());
    }

    #[test]
    fn a_page_of_another_origin_is_ignored() {
        for page in [
            "https://evil.example.org/form",
            "http://console.invalid/form",
            "//evil.example.org/form",
            "/\\evil.example.org/form",
            "/\t/evil.example.org/form",
            "javascript:alert(1)",
        ] {
            assert_eq!(None, taken(page), "{page:?}");
        }
    }

    #[test]
    fn a_malformed_value_is_ignored() {
        for page in ["", "mappings", "?x=1", "#row", "//", "//[::1"] {
            assert_eq!(None, taken(page), "{page:?}");
        }
        let mut bytes = HeaderMap::new();
        bytes.insert(
            CONSOLE_PAGE,
            HeaderValue::from_bytes(b"/caf\xe9").expect("a header value"),
        );
        assert_eq!(None, named(&bytes), "not ASCII");
    }

    #[test]
    fn a_missing_header_names_no_page() {
        assert_eq!(None, named(&HeaderMap::new()));
        let own = HeaderMap::from_iter([(REFERER, HeaderValue::from_static("/mappings"))]);
        assert_eq!(None, named(&own));
    }

    #[test]
    fn a_repeated_header_is_ignored() {
        let mut twice = naming("/a");
        twice.append(CONSOLE_PAGE, HeaderValue::from_static("/b"));
        assert_eq!(None, named(&twice));
    }

    #[test]
    fn the_referer_is_redacted_in_a_debug_rendering() {
        let page = named(&naming("/records/invented-7")).expect("a page");
        assert!(page.is_sensitive());
        assert_eq!("Sensitive", format!("{page:?}"));
    }
}
