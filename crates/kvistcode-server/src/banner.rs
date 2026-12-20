//! What the terminal shows: the address, a pairing link and its QR code.

use std::path::Path;

/// A QR code for `text` drawn with Unicode half blocks, two rows of pixels per line.
pub fn qr(text: &str) -> Option<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    Some(
        code.render::<qrcode::render::unicode::Dense1x2>()
            .quiet_zone(true)
            .build(),
    )
}

fn minutes_left(expires_at_ms: i64) -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    ((expires_at_ms - now + 59_999) / 60_000).max(1)
}

/// The pairing link, its QR code, and how to get another one. `data_dir` is only named in
/// the hint when it isn't the default; `full`: the link was for `--pair --full`.
pub fn pairing(url: &str, expires_at_ms: i64, hint_dir: Option<&Path>, full: bool) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Open this link in a browser to pair it. It works once and expires in {} minutes:\n\n  {url}\n\n",
        minutes_left(expires_at_ms)
    ));
    if let Some(qr) = qr(url) {
        out.push_str(&qr);
        out.push('\n');
    }
    let full = if full { " --full" } else { "" };
    let dir = hint_dir
        .map(|d| format!(" --data-dir {}", shell_word(d)))
        .unwrap_or_default();
    out.push_str(&format!(
        "Need a new link? Run: kvistcode-server --pair{full}{dir}\n"
    ));
    out
}

/// How to pair when no link is shown (under a service manager, whose log others may read).
pub fn pair_hint(hint_dir: Option<&Path>) -> String {
    let dir = hint_dir
        .map(|d| format!(" --data-dir {}", shell_word(d)))
        .unwrap_or_default();
    format!(
        "To pair a browser or phone, run `kvistcode-server --pair{dir}` and open the link it shows. Add --full for your own computer's browser (full access).\n"
    )
}

/// `path` (absolute: see `args::parse`) as one word to paste into a shell, quoted when it
/// holds a space or another character the shell would read.
fn shell_word(path: &Path) -> String {
    let s = path.display().to_string();
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+,:@%=".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// The HTTPS certificate's fingerprint, and what to do with it.
pub fn fingerprint(fingerprint: &str) -> String {
    format!(
        "HTTPS certificate fingerprint (SHA-256):\n\n  {fingerprint}\n\n\
         The server made this certificate itself, so your browser warns about it the first time.\n\
         Check that the fingerprint in the browser's certificate details matches, then continue.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fingerprint_text_says_what_to_compare() {
        let text = fingerprint("AB:CD");
        assert!(text.contains("SHA-256"));
        assert!(text.contains("\n  AB:CD\n"));
        assert!(text.contains("matches"));
    }

    #[test]
    fn qr_is_drawn_for_a_pairing_link() {
        let art = qr("http://127.0.0.1:47821/#pair=abc").unwrap();
        assert!(art.lines().count() > 10);
    }

    #[test]
    fn the_pairing_text_says_when_it_expires_and_how_to_renew() {
        let in_five = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
            + 5 * 60_000;
        let text = pairing("http://127.0.0.1:1/#pair=x", in_five, None, false);
        assert!(text.contains("expires in 5 minutes"));
        assert!(text.contains("kvistcode-server --pair"));
    }

    #[cfg(unix)]
    #[test]
    fn the_renew_hint_names_the_data_folder_as_one_pasteable_word() {
        let hint = |dir: &str| {
            let text = pairing("http://127.0.0.1:1/#pair=x", 0, Some(Path::new(dir)), false);
            text.lines()
                .find_map(|l| l.strip_prefix("Need a new link? Run: kvistcode-server --pair "))
                .unwrap()
                .to_string()
        };
        assert_eq!(hint("/srv/kvistcode"), "--data-dir /srv/kvistcode");
        assert_eq!(hint("/srv/my server"), "--data-dir '/srv/my server'");
        assert_eq!(hint("/srv/it's"), r"--data-dir '/srv/it'\''s'");
    }

    #[test]
    fn the_renew_hint_after_a_full_access_link_asks_for_full_access_again() {
        let hint = |full: bool, dir: Option<&Path>| {
            pairing("http://127.0.0.1:1/#pair=x", 0, dir, full)
                .lines()
                .find_map(|l| l.strip_prefix("Need a new link? Run: "))
                .unwrap()
                .to_string()
        };
        assert_eq!(hint(false, None), "kvistcode-server --pair");
        assert_eq!(hint(true, None), "kvistcode-server --pair --full");
        let dir = std::env::temp_dir().join("kv");
        assert_eq!(
            hint(true, Some(&dir)),
            format!(
                "kvistcode-server --pair --full --data-dir {}",
                shell_word(&dir)
            )
        );
    }

    #[test]
    fn the_service_hint_names_the_data_folder_and_full_access() {
        let plain = pair_hint(None);
        assert!(plain.contains("`kvistcode-server --pair`"), "{plain}");
        assert!(plain.contains("browser or phone") && plain.contains("--full"));
        let dir = std::env::temp_dir().join("kv");
        assert!(pair_hint(Some(&dir)).contains(&format!(
            "`kvistcode-server --pair --data-dir {}`",
            shell_word(&dir)
        )));
    }
}
