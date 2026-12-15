//! Print a spread of generated messages for eyeballing a fixture spec:
//! `cargo run --release -p yapp-fixtures --example sample [count]`

fn main() {
    let count: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(20);
    let data = yapp_fixtures::generate(&yapp_fixtures::FixtureSpec::v1());
    let step = (data.messages.len() / count.max(1)).max(1);
    for m in data.messages.iter().step_by(step).take(count) {
        let preview: String = m.body.chars().take(110).collect();
        let more = if m.body.chars().count() > 110 {
            "…"
        } else {
            ""
        };
        println!(
            "seq {:>6} {} {:<8} [{:>4} chars] {:?}{more}",
            m.seq.map_or(0, |s| s.get()),
            m.created_at.date(),
            m.author.username,
            m.body.chars().count(),
            preview
        );
    }
}
