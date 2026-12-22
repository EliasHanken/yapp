//! The terminal spike's call side: `rights`, `measure SCENARIO`, `view NAME` (a viewer in
//! its own process, for `measure`).
mod measure;
mod rights;
mod room;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["rights"] => rights::run().await,
        ["measure", scenario] => measure::run(scenario).await,
        ["view", token] => measure::view(token).await,
        _ => anyhow::bail!("rights | measure SCENARIO"),
    }
}
