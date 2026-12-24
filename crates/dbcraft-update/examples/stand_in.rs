//! Takes the place of `dbcraft` and `dbcraft-mcp` in the tests of Windows, where a script will not
//! do. The tests write its version after the end of a copy of this program.

use std::io::Read;

fn main() {
    let program = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let end = &program[program.len() - 40..];
    let end = String::from_utf8_lossy(end);
    let version = end.rsplit("VERSION=").next().unwrap().trim();
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("stand-in {version}");
    } else {
        // Running until its input is closed, like the server of an AI client.
        println!("running");
        std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
    }
}
