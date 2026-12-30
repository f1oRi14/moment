//! The report of a problem.
//!
//! It describes this PC, the open videos and what went wrong since moment
//! started. Nothing is sent: GitHub opens with the text already written, and the
//! person decides. Folders, file names and user names are left out, because
//! everyone can read it there.

use std::sync::Mutex;

use windows::{
    Win32::{
        Graphics::Dxgi::{
            CreateDXGIFactory1, DXGI_ADAPTER_FLAG, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
        },
        System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, w},
};

use crate::{
    export,
    project::{Media, SECOND},
};

/// `details` is a field of `.github/ISSUE_TEMPLATE/problem.yml`.
const NEW_ISSUE: &str =
    "https://github.com/f1oRi14/moment/issues/new?template=problem.yml&details=";
/// Windows does not open longer addresses.
const LONGEST_ADDRESS: usize = 2_000;
const MOST_PROBLEMS: usize = 8;
const LONGEST_PROBLEM: usize = 300;

/// What went wrong, oldest first, and how often.
static PROBLEMS: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());

/// Remembers something that went wrong, for the report.
pub fn note(problem: &str) {
    eprintln!("{problem}");
    let names: Vec<String> = ["USERNAME", "COMPUTERNAME"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .collect();
    let text = hide_private(problem, &names);
    let text: String = text.chars().take(LONGEST_PROBLEM).collect();
    let mut problems = PROBLEMS.lock().unwrap_or_else(|broken| broken.into_inner());
    let known = problems.iter().position(|(known, _)| *known == text);
    let times = known.map_or(0, |index| problems.remove(index).1);
    problems.push((text, times + 1));
    if problems.len() > MOST_PROBLEMS {
        problems.remove(0);
    }
}

/// A thread that fails does not close moment, and otherwise nobody would know.
pub fn note_panics() {
    std::panic::set_hook(Box::new(|info| note(&info.to_string())));
}

/// Asks Windows about the graphics cards, so it can take a moment.
pub fn write(videos: &[Media], discord: bool) -> String {
    let problems = PROBLEMS
        .lock()
        .unwrap_or_else(|broken| broken.into_inner())
        .clone();
    let mut lines = vec![
        format!("moment {}", env!("CARGO_PKG_VERSION")),
        windows_version(),
        format!("Graphics card: {}", graphics_cards()),
        format!("Exports with: {}", export::encoder_name()),
        format!(
            "Chosen option: {}",
            if discord { "Discord" } else { "Original" }
        ),
    ];
    lines.extend(videos.iter().map(describe));
    if problems.is_empty() {
        lines.push("No errors".into());
    } else {
        lines.push("Errors, newest first:".into());
        lines.extend(
            problems
                .iter()
                .rev()
                .map(|(text, times)| format!("{times}x {text}")),
        );
    }
    lines.join("\n")
}

fn describe(video: &Media) -> String {
    format!(
        "Video: {} {}x{}, {:.1} FPS, {:.1} s, {:.1} Mbps, {}",
        video.codec,
        video.width,
        video.height,
        video.fps,
        video.duration as f64 / SECOND as f64,
        video.bit_rate as f64 / 1e6,
        if video.has_audio {
            "with sound"
        } else {
            "without sound"
        },
    )
}

fn graphics_cards() -> String {
    let mut names: Vec<String> = Vec::new();
    if let Ok(factory) = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() } {
        for index in 0.. {
            let Ok(card) = (unsafe { factory.EnumAdapters1(index) }) else {
                break;
            };
            let Ok(card) = (unsafe { card.GetDesc1() }) else {
                continue;
            };
            let end = card.Description.iter().position(|letter| *letter == 0);
            let name = String::from_utf16_lossy(&card.Description[..end.unwrap_or(128)]);
            let software = DXGI_ADAPTER_FLAG(card.Flags as i32).0 & DXGI_ADAPTER_FLAG_SOFTWARE.0;
            if software == 0 && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    if names.is_empty() {
        "unknown".into()
    } else {
        names.join(" + ")
    }
}

/// `ProductName` can say Windows 10 in Windows 11. The build does not lie.
fn windows_version() -> String {
    let Some(build) = version_text("CurrentBuildNumber") else {
        return "Windows".into();
    };
    let family = if build.parse::<u32>().is_ok_and(|build| build >= 22_000) {
        11
    } else {
        10
    };
    let version = version_text("DisplayVersion").unwrap_or_default();
    let edition = version_text("EditionID").unwrap_or_default();
    let revision = version_number("UBR").unwrap_or_default();
    format!("Windows {family} {version} {edition} ({build}.{revision})")
}

fn version_text(name: &str) -> Option<String> {
    let mut text = [0_u16; 128];
    let mut size = size_of_val(&text) as u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&raw mut size),
        )
    }
    .ok()
    .ok()?;
    let end = text.iter().position(|letter| *letter == 0)?;
    Some(String::from_utf16_lossy(&text[..end]))
}

fn version_number(name: &str) -> Option<u32> {
    let mut number = 0_u32;
    let mut size = size_of_val(&number) as u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut number).cast()),
            Some(&raw mut size),
        )
    }
    .ok()
    .ok()?;
    Some(number)
}

/// Removes the paths and `names`, and leaves everything on one line.
fn hide_private(text: &str, names: &[String]) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(|line| hide_paths(&without_addresses(line.trim())))
        .filter(|line| !line.is_empty())
        .collect();
    let mut text = lines.join(" | ");
    for name in names.iter().filter(|name| name.len() > 2) {
        let name = name.to_ascii_lowercase();
        let lower = text.to_ascii_lowercase();
        let mut hidden = String::new();
        let mut from = 0;
        for (start, _) in lower.match_indices(&name) {
            hidden.push_str(&text[from..start]);
            hidden.push_str("<name>");
            from = start + name.len();
        }
        hidden.push_str(&text[from..]);
        text = hidden;
    }
    text
}

/// FFmpeg writes `[mov @ 000001f0]`. That number changes every time, so the same
/// problem would look like another one.
fn without_addresses(line: &str) -> String {
    let mut parts = line.split(" @ ");
    let mut result = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.trim_start_matches(|letter: char| letter.is_ascii_hexdigit());
        if rest.starts_with("]") {
            result.push_str(rest);
        } else {
            result.push_str(" @ ");
            result.push_str(part);
        }
    }
    result
}

/// A path can have spaces, but no colon after the one of the drive. So it goes
/// on until the next one, or until the end of the line.
fn hide_paths(line: &str) -> String {
    let mut result = String::new();
    let mut rest = line;
    while let Some(start) = path_start(rest) {
        result.push_str(&rest[..start]);
        result.push_str("<path>");
        // Past `C:\`, `\\?\C:\` or `\\server`.
        let mut end = start + 2;
        if rest[end..].starts_with(r"?\") {
            end += 4;
        }
        rest = rest
            .get(end..)
            .and_then(|path| path.find(':').map(|colon| &path[colon..]))
            .unwrap_or("");
    }
    result + rest
}

/// Finds `C:\`, `C:/` or `\\server`.
fn path_start(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    (0..bytes.len()).find(|&index| {
        let inside_word = index > 0 && bytes[index - 1].is_ascii_alphanumeric();
        match &bytes[index..] {
            [drive, b':', b'\\' | b'/', ..] => drive.is_ascii_alphabetic() && !inside_word,
            [b'\\', b'\\', ..] => true,
            _ => false,
        }
    })
}

/// Opens GitHub in the default browser. `explorer.exe` cannot do it: with a long
/// address it shows the Documents folder.
pub fn open_page(report: &str) -> bool {
    const SMALLEST_SUCCESS: isize = 33;
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(issue_address(report)),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize >= SMALLEST_SUCCESS
}

/// Leaves out the oldest problems if the address would be too long.
fn issue_address(report: &str) -> String {
    let mut lines: Vec<&str> = report.lines().collect();
    loop {
        let address = format!("{NEW_ISSUE}{}", percent_encode(&lines.join("\n")));
        if address.len() <= LONGEST_ADDRESS || lines.pop().is_none() {
            return address;
        }
    }
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_private_is_left() {
        let names = ["Ana Paz".to_owned(), "ANA-PC".to_owned(), "x".to_owned()];
        for (text, expected) in [
            (
                "[in#0 @ 01f] Error opening input: Invalid data\r\n\
                 Error opening input file C:\\Users\\Ana Paz\\My clips\\a b.mp4.\r\n",
                "[in#0] Error opening input: Invalid data | Error opening input file <path>",
            ),
            (
                r"C:\Users\Ana\ñ 1.mp4: No such file or directory",
                "<path>: No such file or directory",
            ),
            (r"\\?\D:\Ana\a.mp4: gone", "<path>: gone"),
            (r"from \\ana-pc\clips\a.mp4", "from <path>"),
            (
                "D:/clips/a.mp4: bad, E:\\b.mp4: bad",
                "<path>: bad, <path>: bad",
            ),
            ("cut C:\\", "cut <path>"),
            ("ana paz at Ana-PC: 100%", "<name> at <name>: 100%"),
        ] {
            assert_eq!(hide_private(text, &names), expected);
        }
    }

    #[test]
    fn the_report_describes_the_pc_and_counts_problems() {
        for problem in [
            "export failed: first",
            "read failed",
            "export failed: first",
        ] {
            note(problem);
        }
        let video = Media {
            path: r"C:\Users\Ana\secret.mp4".into(),
            duration: 30 * SECOND,
            width: 1920,
            height: 1080,
            fps: 59.94,
            codec: "hevc".into(),
            has_audio: true,
            bit_rate: 40_000_000,
        };
        let report = write(&[video], true);
        println!("{report}");
        for expected in [
            concat!("moment ", env!("CARGO_PKG_VERSION"), "\nWindows 1"),
            "\nVideo: hevc 1920x1080, 59.9 FPS, 30.0 s, 40.0 Mbps, with sound\n",
            "2x export failed: first",
            "1x read failed",
        ] {
            assert!(report.contains(expected), "{expected}");
        }
        assert!(report.find("2x export") < report.find("1x read"));
        assert!(!report.contains("secret") && !report.contains("Ana"));
    }

    #[test]
    fn the_address_is_encoded_and_never_too_long() {
        assert_eq!(
            issue_address("moment 1\nA & B: 100% ñ"),
            format!("{NEW_ISSUE}moment%201%0AA%20%26%20B%3A%20100%25%20%C3%B1")
        );
        let long = format!("first line\n{}", "a problem with spaces\n".repeat(300));
        let address = issue_address(&long);
        assert!(address.len() <= LONGEST_ADDRESS && address.contains("first%20line"));
    }
}
