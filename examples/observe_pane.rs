use std::io;
use std::path::Path;
use std::time::Duration;
use tm::observation::Observer;

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(socket), Some(pane), None) = (args.next(), args.next(), args.next()) else {
        return Err(io::Error::other("usage: observe_pane SOCKET PANE_ID"));
    };
    let pane = pane.to_str().unwrap_or_default().trim_start_matches('%')
        .parse().map_err(|_| io::Error::other("invalid pane ID"))?;
    let mut observer = Observer::connect(Path::new(&socket), pane, Duration::from_secs(300))?;
    println!("{}", observer.summary());
    while observer.advance()? {
        println!("{}", observer.summary());
    }
    Ok(())
}
