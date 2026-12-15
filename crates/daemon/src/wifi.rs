use std::process::Command;
use timetracker_core::WifiLocationRule;

/// Detects the active Wi-Fi SSID locally without triggering a blocking rescan,
/// unescaping nmcli terse-mode escape sequences (`\:` and `\\`).
pub fn detect_location_from_wifi(rules: &[WifiLocationRule]) -> Option<String> {
    if rules.is_empty() {
        return None;
    }
    let ssid = current_wifi_ssid()?;
    match_wifi_rule(&ssid, rules)
}

pub fn match_wifi_rule(ssid: &str, rules: &[WifiLocationRule]) -> Option<String> {
    rules
        .iter()
        .find(|r| r.ssid.eq_ignore_ascii_case(ssid))
        .map(|r| r.location.clone())
}

pub fn parse_nmcli_active_ssid(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("yes:") {
            let ssid = unescape_nmcli_terse(rest.trim());
            if !ssid.is_empty() {
                return Some(ssid);
            }
        }
    }
    None
}

fn current_wifi_ssid() -> Option<String> {
    if let Ok(out) = Command::new("nmcli")
        .args(["-t", "-f", "active,ssid", "dev", "wifi", "list", "--rescan", "no"])
        .output()
    {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Some(ssid) = parse_nmcli_active_ssid(&stdout) {
                return Some(ssid);
            }
        }
    }

    if let Ok(out) = Command::new("iwgetid").arg("-r").output() {
        if out.status.success() {
            let ssid = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !ssid.is_empty() {
                return Some(ssid);
            }
        }
    }

    None
}

pub fn unescape_nmcli_terse(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescapes_colons_and_backslashes() {
        assert_eq!(unescape_nmcli_terse(r"Corp\:Office\\5G"), r"Corp:Office\5G");
        assert_eq!(unescape_nmcli_terse("plain-wifi"), "plain-wifi");
        assert_eq!(unescape_nmcli_terse(r"trailing\"), "trailing");
    }

    #[test]
    fn parse_nmcli_active_ssid_finds_active_and_ignores_inactive_or_empty() {
        let out = "no:GuestNet\nyes:Corp\\:Office\\\\5G\nno:Other\n";
        assert_eq!(
            parse_nmcli_active_ssid(out).as_deref(),
            Some(r"Corp:Office\5G")
        );
        assert_eq!(parse_nmcli_active_ssid("no:OnlyInactive\n"), None);
        assert_eq!(parse_nmcli_active_ssid("yes:\nno:Other\n"), None);
    }

    #[test]
    fn match_wifi_rule_is_case_insensitive_and_respects_order() {
        let rules = vec![
            WifiLocationRule {
                ssid: "CorpOffice".to_string(),
                location: "office".to_string(),
            },
            WifiLocationRule {
                ssid: "Home5G".to_string(),
                location: "home_office".to_string(),
            },
        ];
        assert_eq!(
            match_wifi_rule("corpoffice", &rules).as_deref(),
            Some("office")
        );
        assert_eq!(
            match_wifi_rule("HOME5G", &rules).as_deref(),
            Some("home_office")
        );
        assert_eq!(match_wifi_rule("CafeWifi", &rules), None);
        assert_eq!(detect_location_from_wifi(&[]), None);
    }
}
