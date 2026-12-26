//! Searching Openverse for public domain and CC0 pictures.
//!
//! Openverse (run by WordPress.org) needs no account, allows only a few
//! anonymous searches a day, and does not verify licences, so the person is
//! shown each result's licence and source and decides. Nothing about the
//! person or the project is sent: the search words, and a `User-Agent` naming
//! only Fanimate. As the rest of this crate, it uses the system's `curl`.

use std::io::Read;
use std::process::{Command, Stdio};

use serde_json::Value;

/// The licences asked for and accepted.
const LICENCES: [(&str, &str); 2] = [("cc0", "CC0 1.0"), ("pdm", "Public domain")];

/// The most results one search shows.
pub const MOST: usize = 6;

/// The largest picture that is downloaded, in bytes.
pub const LARGEST: u64 = 20 * 1024 * 1024;

/// One picture found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub title: String,
    pub creator: String,
    /// In words: `CC0 1.0` or `Public domain`.
    pub license: String,
    /// The page it is on.
    pub source: String,
    /// The picture itself.
    pub url: String,
    /// A small copy.
    pub thumbnail: String,
}

/// The address of a search.
pub fn search_url(query: &str) -> String {
    let mut words = String::new();
    let words_asked = query.trim();
    // whole letters only, so the address stays readable text
    let end = words_asked
        .char_indices()
        .map(|(at, c)| at + c.len_utf8())
        .take_while(|end| *end <= 200)
        .last()
        .unwrap_or(0);
    for byte in words_asked[..end].bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => words.push(char::from(byte)),
            _ => words.push_str(&format!("%{byte:02X}")),
        }
    }
    format!(
        "https://api.openverse.org/v1/images/?q={words}&license=cc0,pdm&extension=png,jpg,jpeg&mature=false&page_size={MOST}"
    )
}

/// The results in an answer. One with another licence, or without a web
/// address for the picture and its page, is left out.
pub fn parse(body: &str) -> Result<Vec<Found>, String> {
    let value: Value = serde_json::from_str(body)
        .map_err(|_| "Openverse gave an answer that could not be read".to_owned())?;
    let results = value["results"]
        .as_array()
        .ok_or_else(|| "Openverse gave an answer that could not be read".to_owned())?;
    Ok(results
        .iter()
        .filter_map(|r| {
            let text = |key: &str| {
                r[key]
                    .as_str()
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(200)
                    .collect::<String>()
            };
            let address = |key: &str| {
                r[key]
                    .as_str()
                    .filter(|u| {
                        u.starts_with("https://") && u.len() <= 2000 && !u.contains(['\n', '\r', '"'])
                    })
                    .map(str::to_owned)
            };
            let license = r["license"].as_str()?;
            let license = LICENCES.iter().find(|(id, _)| *id == license)?.1.to_owned();
            Some(Found {
                title: Some(text("title"))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "Untitled".into()),
                creator: Some(text("creator"))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "Unknown creator".into()),
                license,
                source: address("foreign_landing_url")?,
                url: address("url")?,
                thumbnail: address("thumbnail")?,
            })
        })
        .take(MOST)
        .collect())
}

/// Fetch `url` over HTTPS only (redirects too), at most `most` bytes.
pub fn get(url: &str, most: u64) -> Result<Vec<u8>, String> {
    get_within(url, most, 60)
}

/// [`get`], giving up after `seconds`.
pub fn get_within(url: &str, most: u64, seconds: u32) -> Result<Vec<u8>, String> {
    let unreachable = || "The site could not be reached. Check your connection.".to_owned();
    if !url.starts_with("https://") {
        return Err("Only https addresses are opened.".to_owned());
    }
    let mut command = Command::new("curl");
    command
        // an address with brackets in it is one address, not a pattern
        .args(["--silent", "--globoff", "--location", "--max-redirs", "5"])
        .args(["--max-time", &seconds.to_string()])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--user-agent", concat!("Fanimate/", env!("CARGO_PKG_VERSION"))])
        .args(["--max-filesize", &most.to_string()])
        .args(["--write-out", "\n%{http_code}"])
        // after `--`, so an address is never read as an option
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|_| "Searching needs curl, which was not found.".to_owned())?;
    let mut out = Vec::new();
    let read = child
        .stdout
        .take()
        .map(|o| o.take(most + 16).read_to_end(&mut out));
    if out.len() as u64 > most + 8 {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| unreachable())?;
    if !matches!(read, Some(Ok(_))) || out.len() as u64 > most + 8 || status.code() == Some(63) {
        return Err("The file is too large.".to_owned());
    }
    let cut = out.iter().rposition(|b| *b == b'\n').ok_or_else(unreachable)?;
    // a transfer that broke off or ran out of time still says 200
    if !status.success() {
        return Err(unreachable());
    }
    let code = std::str::from_utf8(&out[cut + 1..])
        .unwrap_or("")
        .trim()
        .to_owned();
    out.truncate(cut);
    match code.as_str() {
        "200" => Ok(out),
        "429" => Err("Openverse allows only a few searches a day. Try again tomorrow.".to_owned()),
        "000" => Err(unreachable()),
        other => Err(format!("The site answered with error {other}.")),
    }
}

/// Search, returning what may be used.
pub fn search(query: &str) -> Result<Vec<Found>, String> {
    if query.trim().is_empty() {
        return Err("Say what to search for.".to_owned());
    }
    let body = get(&search_url(query), 2 * 1024 * 1024)?;
    parse(&String::from_utf8_lossy(&body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_search_sends_only_the_words() {
        let url = search_url(" an oak & \"leaf\" ");
        assert!(url.starts_with(
            "https://api.openverse.org/v1/images/?q=an%20oak%20%26%20%22leaf%22&license=cc0,pdm"
        ));
    }

    #[test]
    fn only_public_domain_and_cc0_over_https_are_kept() {
        let result = |license: &str, url: &str| {
            json!({"title": "Oak", "creator": null, "license": license, "url": url,
                   "foreign_landing_url": "https://example.org/oak", "thumbnail": "https://example.org/t"})
        };
        let body = json!({"results": [
            result("cc0", "https://example.org/a.png"),
            result("by", "https://example.org/b.png"),
            result("pdm", "http://example.org/c.png"),
            result("pdm", "https://example.org/d.png"),
        ]})
        .to_string();
        let found = parse(&body).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].license, "CC0 1.0");
        assert_eq!(found[0].creator, "Unknown creator");
        assert_eq!(found[1].license, "Public domain");
        assert!(parse("<html>").is_err());
        assert!(parse("{}").is_err());
    }

    #[test]
    fn a_long_query_is_cut_between_letters() {
        let url = search_url(&"\u{6728}".repeat(100));
        let words = url.split("?q=").nth(1).unwrap().split('&').next().unwrap();
        // whole letters only: three bytes, nine characters each
        assert_eq!(words.len() % 9, 0, "{}", words.len());
    }

    #[test]
    fn only_https_is_opened() {
        assert!(get("file:///etc/passwd", 10).is_err());
        assert!(get("http://example.org", 10).is_err());
    }
}
