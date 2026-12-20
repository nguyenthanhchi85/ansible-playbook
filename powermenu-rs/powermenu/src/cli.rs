//! Command line, compatible with PowerMenu 1.51.

use pm_common::*;

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    On,
    Off,
    Toggle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Quiet,
    Close,
    About,
    Help,
    HideSelf(bool),
    Minimized(bool, String),
    Topmost(Toggle, String),
    Transparency(String, u8),
    Enable(u32),
    Disable(u32),
    /// Internal: run as the 32-bit hook host started by the 64-bit instance.
    Helper32,
}

pub const USAGE: &str = "\
PowerMenu adds Priority, Transparency, Always On Top and Minimize To Tray \
to the system menu (Alt+Space or right-click on the title bar) of every window.

Command line options:
  -quiet                         no message boxes
  -close                         exit and restore all windows in the tray
  -about                         show the about box
  -help                          show this help
  -hideself on|off               hide/show PowerMenu's own tray icon
  -minimized on|off \"title\"      minimize/restore windows whose title contains \"title\"
  -topmost on|off|toggle \"title\" make windows always on top
  -transparency \"title\" level    set transparency in percent (0 = opaque, max 95)
  -enable  priority|transparency|alwaysontop|minimizetotray
  -disable priority|transparency|alwaysontop|minimizetotray

Example:  PowerMenu.exe -hideself on";

fn ext(name: &str) -> Result<u32, String> {
    match name.to_ascii_lowercase().as_str() {
        "priority" => Ok(EXT_PRIORITY),
        "transparency" => Ok(EXT_TRANSPARENCY),
        "alwaysontop" | "topmost" => Ok(EXT_ALWAYS_ON_TOP),
        "minimizetotray" | "tray" => Ok(EXT_MINIMIZE_TO_TRAY),
        "all" => Ok(EXT_ALL),
        _ => Err(format!("Unknown extension: {name}")),
    }
}

fn on_off(v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" => Ok(true),
        "off" | "0" | "false" | "no" => Ok(false),
        _ => Err(format!("Expected on or off, got: {v}")),
    }
}

pub fn parse(args: &[String]) -> Result<Vec<Cmd>, String> {
    let mut out = Vec::new();
    let mut it = args.iter();
    let next = |opt: &str, it: &mut std::slice::Iter<String>| {
        it.next().cloned().ok_or_else(|| format!("Missing value after -{opt}"))
    };
    while let Some(arg) = it.next() {
        let opt = arg.trim_start_matches(['-', '/']).to_ascii_lowercase();
        if opt.len() == arg.len() {
            return Err(format!("Unexpected argument: {arg}"));
        }
        let cmd = match opt.as_str() {
            "quiet" => Cmd::Quiet,
            "close" | "exit" => Cmd::Close,
            "about" => Cmd::About,
            "help" | "?" | "h" => Cmd::Help,
            "helper32" => Cmd::Helper32,
            "hideself" => Cmd::HideSelf(on_off(&next(&opt, &mut it)?)?),
            "minimized" => {
                let on = on_off(&next(&opt, &mut it)?)?;
                Cmd::Minimized(on, next(&opt, &mut it)?)
            }
            "topmost" => {
                let mode = match next(&opt, &mut it)?.to_ascii_lowercase().as_str() {
                    "on" => Toggle::On,
                    "off" => Toggle::Off,
                    "toggle" => Toggle::Toggle,
                    v => return Err(format!("Expected on, off or toggle, got: {v}")),
                };
                Cmd::Topmost(mode, next(&opt, &mut it)?)
            }
            "transparency" => {
                let title = next(&opt, &mut it)?;
                let level = next(&opt, &mut it)?;
                let level: u8 = level
                    .trim_end_matches('%')
                    .parse()
                    .map_err(|_| format!("Invalid transparency level: {level}"))?;
                Cmd::Transparency(title, level.min(95))
            }
            "enable" => Cmd::Enable(ext(&next(&opt, &mut it)?)?),
            "disable" => Cmd::Disable(ext(&next(&opt, &mut it)?)?),
            _ => return Err(format!("Unknown option: {arg}")),
        };
        out.push(cmd);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_original_examples() {
        assert_eq!(parse(&s(&["-hideself", "on"])).unwrap(), vec![Cmd::HideSelf(true)]);
        assert_eq!(
            parse(&s(&["-minimized", "on", "Notepad"])).unwrap(),
            vec![Cmd::Minimized(true, "Notepad".into())]
        );
        assert_eq!(
            parse(&s(&["-topmost", "toggle", "Notepad"])).unwrap(),
            vec![Cmd::Topmost(Toggle::Toggle, "Notepad".into())]
        );
        assert_eq!(
            parse(&s(&["-transparency", "Notepad", "50"])).unwrap(),
            vec![Cmd::Transparency("Notepad".into(), 50)]
        );
        assert_eq!(
            parse(&s(&["/Quiet", "-disable", "priority", "-enable", "minimizetotray"])).unwrap(),
            vec![Cmd::Quiet, Cmd::Disable(EXT_PRIORITY), Cmd::Enable(EXT_MINIMIZE_TO_TRAY)]
        );
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse(&s(&["-hideself"])).is_err());
        assert!(parse(&s(&["-enable", "foo"])).is_err());
        assert!(parse(&s(&["notepad"])).is_err());
        assert!(parse(&s(&["-transparency", "x", "abc"])).is_err());
    }
}
