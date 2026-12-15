//! Print a spread of generated messages for eyeballing a fixture spec:
//! `cargo run --release -p yapp-fixtures --example sample [count] [v1|v2]`
//! (v2's spread is of its thread replies, the part it adds to v1).

fn main() {
    let mut args = std::env::args().skip(1);
    let count: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(20);
    let (spec, threads_only) = match args.next().as_deref() {
        Some("v2") => (yapp_fixtures::FixtureSpec::v2(), true),
        _ => (yapp_fixtures::FixtureSpec::v1(), false),
    };
    let data = yapp_fixtures::generate(&spec);
    let shown: Vec<_> = data
        .messages
        .iter()
        .filter(|m| !threads_only || m.thread_root.is_some())
        .collect();
    let step = (shown.len() / count.max(1)).max(1);
    for m in shown.iter().step_by(step).take(count) {
        let preview: String = m.body.chars().take(110).collect();
        let more = if m.body.chars().count() > 110 {
            "…"
        } else {
            ""
        };
        println!(
            "seq {:>6?} thread seq {:>5?} {} {:<8} [{:>4} chars] {:?}{more}",
            m.seq.map(|s| s.get()),
            m.thread_seq.map(|s| s.get()),
            m.created_at.date(),
            m.author.username,
            m.body.chars().count(),
            preview
        );
    }
}
