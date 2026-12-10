//! Alert rules shared by the desktop app and kvistcode-server: quiet hours and the phone push
//! (ntfy) URL check, used by the settings save path of both and by the desktop's attention engine.

use chrono::NaiveTime;
use kvistcode_core::QuietHours;

/// "HH:MM" as a time of day.
pub fn parse_hhmm(s: &str) -> Option<NaiveTime> {
    let (h, m) = s.trim().split_once(':')?;
    NaiveTime::from_hms_opt(h.trim().parse().ok()?, m.trim().parse().ok()?, 0)
}

/// Validates one quiet-hours bound for the settings save path: exactly "HH:MM",
/// 00:00–23:59.
pub fn validate_hhmm(s: &str) -> Result<(), String> {
    let bytes = s.as_bytes();
    let well_formed = bytes.len() == 5
        && bytes[2] == b':'
        && [0, 1, 3, 4].iter().all(|&i| bytes[i].is_ascii_digit());
    let in_range = well_formed && {
        let h = (bytes[0] - b'0') * 10 + (bytes[1] - b'0');
        let m = (bytes[3] - b'0') * 10 + (bytes[4] - b'0');
        h < 24 && m < 60
    };
    if in_range {
        Ok(())
    } else {
        Err(format!(
            "Quiet hours must be times like 22:00 (00:00 to 23:59), not {s:?}"
        ))
    }
}

/// Validates quiet hours for the settings save path. Disabled quiet hours may hold
/// anything (they're never read).
pub fn validate_quiet_hours(q: &QuietHours) -> Result<(), String> {
    if !q.enabled {
        return Ok(());
    }
    validate_hhmm(&q.start)?;
    validate_hhmm(&q.end)
}

/// `start..end` in local time; ranges may wrap midnight ("22:00".."08:00").
/// start == end means "all day".
pub fn quiet_hours_active(q: &QuietHours, now: NaiveTime) -> bool {
    if !q.enabled {
        return false;
    }
    let (Some(start), Some(end)) = (parse_hhmm(&q.start), parse_hhmm(&q.end)) else {
        return false;
    };
    if start == end {
        true
    } else if start < end {
        now >= start && now < end
    } else {
        now >= start || now < end
    }
}

/// Validates an ntfy topic URL (settings save path and before every push): https
/// (plain http only to this computer or a private network), no user name/password in
/// it, and a topic.
pub fn validate_ntfy_url(raw: &str) -> Result<(), String> {
    let raw = raw.trim();
    let url = url::Url::parse(raw).map_err(|e| format!("not a valid URL ({e})"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(
            "don't put a user name or password in the ntfy URL; use an access token (?auth=…)"
                .into(),
        );
    }
    let host = url.host_str().unwrap_or_default();
    if host.is_empty() {
        return Err("the ntfy URL needs a server, e.g. https://ntfy.sh/your-topic".into());
    }
    match url.scheme() {
        "https" => {}
        "http" if is_local_host(host) => {}
        "http" => {
            return Err("use https:// for the ntfy server (plain http only for this computer or a private network)".into())
        }
        _ => return Err("the ntfy URL must start with https://".into()),
    }
    if url.path().trim_matches('/').is_empty() {
        return Err("add your topic to the URL, e.g. https://ntfy.sh/your-topic".into());
    }
    Ok(())
}

/// Loopback, private, link-local and CGNAT (Tailscale) addresses, and names that only
/// resolve locally (localhost, single-label names, .local, .lan, .home.arpa,
/// .internal, Tailscale's .ts.net).
fn is_local_host(host: &str) -> bool {
    use std::net::IpAddr;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        let v4_local = |v4: std::net::Ipv4Addr| {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
        };
        return match ip {
            IpAddr::V4(v4) => v4_local(v4),
            IpAddr::V6(v6) => {
                let first = v6.segments()[0];
                v6.is_loopback()
                    || (first & 0xfe00) == 0xfc00
                    || (first & 0xffc0) == 0xfe80
                    || v6.to_ipv4_mapped().is_some_and(v4_local)
            }
        };
    }
    let name = bare.trim_end_matches('.').to_ascii_lowercase();
    !name.contains('.')
        || [
            ".localhost",
            ".local",
            ".lan",
            ".home.arpa",
            ".internal",
            ".ts.net",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}
