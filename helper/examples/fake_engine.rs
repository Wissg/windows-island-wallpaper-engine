//! Stands in for `wallpaper64.exe` in the tests: runs until killed, or appends
//! a `-control` command to `calls.txt` next to it.

use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        std::thread::sleep(std::time::Duration::from_secs(120));
        return;
    }
    let calls = std::env::current_exe().unwrap().with_file_name("calls.txt");
    let mut file = std::fs::File::options()
        .create(true)
        .append(true)
        .open(calls)
        .unwrap();
    writeln!(file, "{}", args.join(" ")).unwrap();
}
