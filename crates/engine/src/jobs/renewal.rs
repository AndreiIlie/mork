//! The CLIs that Mork runs on the host to renew a login. One ended halfway can lose the refresh token it has already
//! spent, so each is left until the login file has the result, or for longer than it waits for its provider.

use std::io::{self, Write};
use std::process::ChildStdin;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::launch::recv_line;
use super::maintenance::{Cancel, Run, Started};
use crate::{cli, clock, random};

/// Whether the login file has the result.
pub type Kept<'a> = &'a (dyn Fn() -> bool + Sync);

/// The longest a renewal by Claude, by Codex, by agy and by Vibe takes.
pub const CLAUDE_CUT: Duration = Duration::from_secs(45);
pub const CODEX_CUT: Duration = Duration::from_secs(60);
pub const AGY_CUT: Duration = Duration::from_secs(45);
pub const VIBE_CUT: Duration = Duration::from_secs(45);

// Claude gives up a renewal under way seconds after its input closes. Its own wait for the provider is about 30 s.
const CLAUDE_WAITS: Duration = Duration::from_secs(40);
const CLAUDE_ASK: &str = r#"{"type":"control_request","request_id":"mork-login","request":{"subtype":"initialize"}}"#;

// Told not to renew, Codex still does when its access was refused or is ending. Told to at once, it would then renew
// twice, and answer before it has stored the second result.
const CODEX_ASK: &str = r#"{"jsonrpc":"2.0","id":2,"method":"account/read","params":{"refreshToken":false}}"#;
const CODEX_RENEW: &str = r#"{"jsonrpc":"2.0","id":3,"method":"account/read","params":{"refreshToken":true}}"#;

/// Has Claude renew the login its environment names, without asking any model.
pub fn claude(run: &Run, kept: Kept<'_>) -> io::Result<()> {
    run.exchange(&Cancel::default(), |mut stdin, _rx, started| {
        let start = clock::instant();
        say(&mut stdin, CLAUDE_ASK);
        leave(started, kept, start, CLAUDE_WAITS);
        drop(stdin);
        started.exited(start, CLAUDE_CUT).unwrap_or_else(|| Err(io::Error::other("it didn't end")))
    })
}

/// Has Codex renew the login in its home. `greeting` opens the exchange, before its request 2.
pub fn codex(run: &Run, greeting: &[&str], kept: Kept<'_>) -> io::Result<()> {
    run.exchange(&Cancel::default(), |mut stdin, rx, started| {
        let start = clock::instant();
        greeting.iter().chain([&CODEX_ASK]).for_each(|l| say(&mut stdin, l));
        let mut refused = asked(rx, 2, start)?;
        if !refused && !kept() {
            say(&mut stdin, CODEX_RENEW);
            refused = asked(rx, 3, start)?;
        }
        if refused {
            leave(started, kept, start, CODEX_CUT);
        }
        Ok(())
    })
}

/// Has agy renew the login in its home, whose access has ended, by asking for its usage.
pub fn agy(run: &Run) -> io::Result<()> {
    run.read(&[], AGY_CUT, &Cancel::default()).map(drop)
}

/// Has Vibe renew the login in its home, marked as ended, by asking for its account.
pub fn vibe(run: &Run) -> io::Result<()> {
    let session = random::uuid()?;
    run.exchange(&Cancel::default(), |stdin, rx, _| {
        let mut stdin = stdin.ok_or_else(|| io::Error::other("missing vibe-app-server stdin"))?;
        cli::vibe::account_exchange(&mut stdin, rx, &session, run.cwd(), VIBE_CUT).map(drop)
    })
}

fn say(stdin: &mut Option<ChildStdin>, line: &str) {
    if let Some(input) = stdin.as_mut() {
        let _ = writeln!(input, "{line}");
    }
}

// Waits for the answer to request `id`: whether it is that the provider refused the login.
fn asked(rx: &Receiver<String>, id: u64, start: Instant) -> io::Result<bool> {
    while let Some(line) = recv_line(rx, start, CODEX_CUT)? {
        let Ok(said) = serde_json::from_str::<Value>(&line) else { continue };
        if said.get("id").and_then(Value::as_u64) == Some(id) {
            return Ok(refused(&said));
        }
    }
    Err(io::Error::new(io::ErrorKind::UnexpectedEof, "it ended with no answer"))
}

/// Whether Codex answers that the provider refused its login, which it then renews without saying so.
pub fn refused(said: &Value) -> bool {
    said.get("error").is_some_and(|e| e.to_string().contains("401"))
}

// Leaves the CLI to its renewal until the login file has the result, or it ends, or `most` has passed since `start`.
fn leave(started: &mut Started<'_>, kept: Kept<'_>, start: Instant, most: Duration) {
    while !kept() && clock::elapsed(start) < most && matches!(started.ended(), Ok(None)) {
        clock::sleep(Duration::from_millis(50));
    }
}
