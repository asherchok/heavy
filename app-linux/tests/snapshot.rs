//! Reads what `heavy snapshot` prints, from this version of the command and from older ones.
use heavy_app::data::*;

const START: &str = r#"{"available_mb": 20480, "total_mb": 36864, "swap_mb": 0, "pressure": 1, "enabled": true,
    "groups": [], "active": [], "recent": []"#;

#[test]
fn a_command_without_simulators_still_works() {
    assert!(parse::<Snapshot>(&format!("{START}}}")).unwrap().simulators.is_empty());
    assert!(parse::<Snapshot>(&format!("{START}, \"simulators\": []}}")).unwrap().simulators.is_empty());
}

#[test]
fn simulators_are_read() {
    let text = format!("{START}, {}}}", r#""simulators": [
        {"udid": "Pixel_9", "serial": "emulator-5584", "name": "Pixel_9", "os": "Android 15 (API 35)", "mb": 3584.5, "state": "in_use",
         "opened_by_heavy": true, "session": "s1", "text": "in use by \"Fix login\" for 3m"},
        {"udid": "Tablet", "serial": null, "name": "Tablet", "os": "Android 14 (API 34)", "mb": 0, "state": "user",
         "opened_by_heavy": false, "session": null, "text": "opened by you or outside Heavy; Heavy leaves it alone"}]"#);
    let read = parse::<Snapshot>(&text).unwrap().simulators;
    assert_eq!(read[0], Simulator {
        udid: "Pixel_9".into(), name: "Pixel_9".into(), os: "Android 15 (API 35)".into(), mb: 3584.5, state: "in_use".into(),
        opened_by_heavy: true, text: "in use by \"Fix login\" for 3m".into(),
    });
    assert_eq!(read.iter().map(Simulator::can_keep).collect::<Vec<_>>(), [true, false]);
    assert!(!Simulator { state: "closing".into(), ..read[0].clone() }.can_keep());
}
