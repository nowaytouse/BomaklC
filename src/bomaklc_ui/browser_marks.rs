//! Embedded, original geometric browser-family marks; names remain visible in the UI.

pub fn asset_path(name: &str) -> Option<&'static str> {
    Some(match name {
        "Chrome"
        | "Google Chrome"
        | "Google Chrome Beta"
        | "Google Chrome Dev"
        | "Google Chrome Canary" => "browser-marks/chrome.svg",
        "Chromium" => "browser-marks/chromium.svg",
        "Brave" | "Brave Beta" | "Brave Nightly" => "browser-marks/brave.svg",
        "Edge"
        | "Microsoft Edge"
        | "Microsoft Edge Beta"
        | "Microsoft Edge Dev"
        | "Microsoft Edge Canary" => "browser-marks/edge.svg",
        "Arc" => "browser-marks/arc.svg",
        "Vivaldi" => "browser-marks/vivaldi.svg",
        "Firefox" | "Firefox Nightly" => "browser-marks/firefox.svg",
        "Waterfox" => "browser-marks/waterfox.svg",
        "LibreWolf" => "browser-marks/librewolf.svg",
        "Floorp" => "browser-marks/floorp.svg",
        "Zen Browser" => "browser-marks/zen.svg",
        "Safari" | "Safari Technology Preview" => "browser-marks/safari.svg",
        _ => return None,
    })
}

pub fn asset_bytes(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "browser-marks/chrome.svg" => include_bytes!("../../assets/browser-marks/chrome.svg"),
        "browser-marks/chromium.svg" => include_bytes!("../../assets/browser-marks/chromium.svg"),
        "browser-marks/brave.svg" => include_bytes!("../../assets/browser-marks/brave.svg"),
        "browser-marks/edge.svg" => include_bytes!("../../assets/browser-marks/edge.svg"),
        "browser-marks/arc.svg" => include_bytes!("../../assets/browser-marks/arc.svg"),
        "browser-marks/vivaldi.svg" => include_bytes!("../../assets/browser-marks/vivaldi.svg"),
        "browser-marks/firefox.svg" => include_bytes!("../../assets/browser-marks/firefox.svg"),
        "browser-marks/waterfox.svg" => include_bytes!("../../assets/browser-marks/waterfox.svg"),
        "browser-marks/librewolf.svg" => include_bytes!("../../assets/browser-marks/librewolf.svg"),
        "browser-marks/floorp.svg" => include_bytes!("../../assets/browser-marks/floorp.svg"),
        "browser-marks/zen.svg" => include_bytes!("../../assets/browser-marks/zen.svg"),
        "browser-marks/safari.svg" => include_bytes!("../../assets/browser-marks/safari.svg"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognized_names_resolve_to_embedded_marks_and_unknowns_do_not() {
        for name in [
            "Google Chrome",
            "Google Chrome Beta",
            "Google Chrome Dev",
            "Google Chrome Canary",
            "Brave",
            "Brave Beta",
            "Brave Nightly",
            "Microsoft Edge",
            "Microsoft Edge Beta",
            "Microsoft Edge Dev",
            "Microsoft Edge Canary",
            "Chromium",
            "Arc",
            "Vivaldi",
            "Firefox",
            "Firefox Nightly",
            "Waterfox",
            "LibreWolf",
            "Floorp",
            "Zen Browser",
            "Safari",
            "Safari Technology Preview",
        ] {
            let path = asset_path(name).unwrap();
            assert!(std::str::from_utf8(asset_bytes(path).unwrap())
                .unwrap()
                .contains("<svg"));
        }
        assert_eq!(asset_path("Unknown browser"), None);
        assert_eq!(asset_path("Brave counterfeit"), None);
        assert_eq!(asset_bytes("https://example.com/icon.svg"), None);
    }
}
