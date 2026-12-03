use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::{Duration, Instant};
use tm::observation::Observer;

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(bootstrap), Some(resume), Some(pane), None) =
        (args.next(), args.next(), args.next(), args.next())
    else {
        return Err(io::Error::other("usage: qualification_resume BOOTSTRAP_SOCKET RESUME_SOCKET PANE_ID"));
    };
    let pane = pane.to_str().unwrap_or_default().trim_start_matches('%')
        .parse().map_err(|_| io::Error::other("invalid pane ID"))?;
    let timeout = Duration::from_secs(8);
    let mut observer = Observer::connect(Path::new(&bootstrap), pane, timeout)?;
    if !observer.summary().contains("READY") {
        return Err(io::Error::other("fixture not ready at the bootstrap cut"));
    }
    let mut out = io::stdout().lock();
    writeln!(out, "READY")?;
    out.flush()?;
    let mut expected = String::new();
    io::stdin().lock().read_line(&mut expected)?;
    let expected = expected.trim_end();
    if expected.is_empty() {
        return Err(io::Error::other("missing expected suffix marker"));
    }
    let start = Instant::now();
    observer.reconnect(Path::new(&resume), timeout)?;
    let fence = start.elapsed();
    let mut records = 0;
    while observer.advance()? {
        records += 1;
        let visible = observer.summary();
        if visible.contains(expected) && visible.contains("FINISHED") {
            let applied = start.elapsed();
            writeln!(out, "{} {} {}", fence.as_nanos(), applied.as_nanos(), records)?;
            writeln!(out, "{visible}")?;
            return Ok(());
        }
    }
    Err(io::Error::other("pane ended before replay reached the marker"))
}
