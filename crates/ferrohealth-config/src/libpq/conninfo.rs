// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The parameters of a libpq connection string the transport rule reads:
//! `host`, `hostaddr` and `sslmode`, from the URI form and the keyword/value
//! form (PostgreSQL 19 documentation, section 32.1.1).

use std::iter::Peekable;
use std::net::IpAddr;
use std::str::Chars;

use percent_encoding::percent_decode_str;

use super::SslMode;

/// The URI scheme designators libpq reads.
const SCHEMES: [&str; 2] = ["postgresql://", "postgres://"];

/// The parameters of one connection string the transport rule reads.
#[derive(Debug, Default)]
pub(super) struct Conninfo {
    sslmode: Option<SslMode>,
    hosts: Vec<String>,
    hostaddrs: Vec<String>,
}

impl Conninfo {
    /// Reads `text` in the URI form when it opens with a scheme designator
    /// and in the keyword/value form otherwise.
    pub(super) fn parse(text: &str) -> Result<Self, &'static str> {
        let mut conninfo = Self::default();
        match SCHEMES.iter().find_map(|scheme| text.strip_prefix(scheme)) {
            Some(rest) => conninfo.uri(rest)?,
            None => {
                for (keyword, value) in keywords(text)? {
                    conninfo.set(&keyword, &value)?;
                }
            }
        }
        Ok(conninfo)
    }

    pub(super) const fn sslmode(&self) -> Option<SslMode> {
        self.sslmode
    }

    /// Whether every host the string reaches is a loopback address,
    /// `localhost` or a Unix socket; a `hostaddr` stands in for its `host`.
    pub(super) fn is_local(&self) -> bool {
        // NOTE: PostgreSQL 19 documentation, section 32.1.2; a nonempty hostaddr gives the address libpq connects to.
        let count = self.hosts.len().max(self.hostaddrs.len());
        count > 0
            && (0..count).all(|index| {
                match self.hostaddrs.get(index).filter(|addr| !addr.is_empty()) {
                    Some(addr) => is_loopback(addr),
                    None => self
                        .hosts
                        .get(index)
                        .is_some_and(|host| is_local_host(host)),
                }
            })
    }

    /// Reads the URI form after its scheme designator.
    fn uri(&mut self, rest: &str) -> Result<(), &'static str> {
        let rest = rest.split_once('#').map_or(rest, |(before, _)| before);
        let (hierarchy, query) = rest.split_once('?').unwrap_or((rest, ""));
        let authority = hierarchy
            .split_once('/')
            .map_or(hierarchy, |(authority, _)| authority);
        let hostspec = authority
            .rsplit_once('@')
            .map_or(authority, |(_, hosts)| hosts);
        self.hosts = hostspec
            .split(',')
            .map(uri_host)
            .collect::<Result<_, _>>()?;
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (keyword, value) = pair
                .split_once('=')
                .ok_or("a URI query parameter without a value")?;
            let keyword = decode(keyword)?;
            let value = decode(value)?;
            // NOTE: PostgreSQL 19 documentation, section 32.1.1.2; libpq reads ssl=true as sslmode=require.
            if keyword == "ssl" && value == "true" {
                self.sslmode = Some(SslMode::Require);
            } else {
                self.set(&keyword, &value)?;
            }
        }
        Ok(())
    }

    /// Takes one parameter; a later one replaces an earlier one.
    fn set(&mut self, keyword: &str, value: &str) -> Result<(), &'static str> {
        match keyword {
            "sslmode" => {
                self.sslmode =
                    Some(SslMode::from_keyword(value).ok_or("an sslmode libpq does not know")?);
            }
            "host" => self.hosts = value.split(',').map(str::to_owned).collect(),
            "hostaddr" => self.hostaddrs = value.split(',').map(str::to_owned).collect(),
            "dbname" if value.contains('=') || SCHEMES.iter().any(|s| value.starts_with(s)) => {
                return Err("a dbname that holds a connection string");
            }
            _ => {}
        }
        Ok(())
    }
}

/// The host of one `host[:port]` of a URI's authority, percent-decoded.
fn uri_host(spec: &str) -> Result<String, &'static str> {
    if let Some(bracketed) = spec.strip_prefix('[') {
        let (address, after) = bracketed
            .split_once(']')
            .ok_or("an IPv6 address without its closing bracket")?;
        if !(after.is_empty() || after.starts_with(':')) {
            return Err("text after an IPv6 address that is no port");
        }
        return decode(address);
    }
    decode(spec.split_once(':').map_or(spec, |(host, _)| host))
}

fn decode(text: &str) -> Result<String, &'static str> {
    percent_decode_str(text)
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .map_err(|_not_utf8| "a percent-encoded part that is not UTF-8")
}

/// The pairs of the keyword/value form: settings apart by whitespace, an
/// optional space around `=`, and a value in single quotes or bare, with
/// `\'` and `\\` escaped.
fn keywords(text: &str) -> Result<Vec<(String, String)>, &'static str> {
    let mut pairs = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        skip_whitespace(&mut chars);
        if chars.peek().is_none() {
            return Ok(pairs);
        }
        let mut keyword = String::new();
        while let Some(c) = chars.next_if(|c| !c.is_whitespace() && *c != '=') {
            keyword.push(c);
        }
        if keyword.is_empty()
            || !keyword
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err("a keyword libpq does not read");
        }
        skip_whitespace(&mut chars);
        if chars.next() != Some('=') {
            return Err("a keyword without =");
        }
        skip_whitespace(&mut chars);
        let value = if chars.next_if_eq(&'\'').is_some() {
            quoted_value(&mut chars)?
        } else {
            bare_value(&mut chars)
        };
        pairs.push((keyword, value));
    }
}

/// Moves `chars` past the whitespace at its head.
fn skip_whitespace(chars: &mut Peekable<Chars<'_>>) {
    while chars.next_if(|c| c.is_whitespace()).is_some() {}
}

/// The rest of a value whose opening quote `chars` has passed, up to and
/// past its closing quote.
fn quoted_value(chars: &mut Peekable<Chars<'_>>) -> Result<String, &'static str> {
    let mut value = String::new();
    loop {
        match chars.next() {
            Some('\'') => return Ok(value),
            Some('\\') => value.push(chars.next().ok_or("an unterminated quoted value")?),
            Some(c) => value.push(c),
            None => return Err("an unterminated quoted value"),
        }
    }
}

/// A bare value: the characters up to the next whitespace.
fn bare_value(chars: &mut Peekable<Chars<'_>>) -> String {
    let mut value = String::new();
    while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
        value.push(if c == '\\' {
            chars.next().unwrap_or(c)
        } else {
            c
        });
    }
    value
}

/// Whether `host` names a Unix socket directory, an abstract socket,
/// `localhost` or a loopback address.
fn is_local_host(host: &str) -> bool {
    // NOTE: PostgreSQL 19 documentation, section 32.1.2; a host that opens with / or @ is a Unix-domain socket.
    host.starts_with('/')
        || host.starts_with('@')
        || host.eq_ignore_ascii_case("localhost")
        || is_loopback(host)
}

fn is_loopback(address: &str) -> bool {
    address
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

#[cfg(test)]
mod tests {
    use super::{Conninfo, keywords};
    use crate::libpq::SslMode;

    #[test]
    fn a_quoted_value_keeps_its_spaces_and_escapes() {
        let pairs = keywords(r"host = '/run/my \'pg\' dir' sslmode=verify-full port=5432").unwrap();
        assert_eq!(
            vec![
                ("host".to_owned(), "/run/my 'pg' dir".to_owned()),
                ("sslmode".to_owned(), "verify-full".to_owned()),
                ("port".to_owned(), "5432".to_owned()),
            ],
            pairs
        );
    }

    #[test]
    fn an_empty_quoted_value_is_read() {
        let pairs = keywords("password='' host=db").unwrap();
        assert_eq!(("password".to_owned(), String::new()), pairs[0]);
    }

    #[test]
    fn a_later_parameter_replaces_an_earlier_one() {
        let conninfo = Conninfo::parse("sslmode=disable sslmode=verify-full").unwrap();
        assert_eq!(Some(SslMode::VerifyFull), conninfo.sslmode());
    }

    #[test]
    fn the_uri_hosts_are_split_and_decoded() {
        let conninfo =
            Conninfo::parse("postgresql://u:p%40ss@%2Frun%2Fpg,[::1]:5433,db.example.org:5432/x")
                .unwrap();
        assert_eq!(vec!["/run/pg", "::1", "db.example.org"], conninfo.hosts);
    }
}
