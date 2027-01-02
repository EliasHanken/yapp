#[cfg(unix)]
use std::ffi::OsString;
use std::io::{stdin, stdout};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};
use panel_helper::terminal_safe;
#[cfg(unix)]
use yapp_agent::check::Way;
use yapp_agent::claude::Version;
use yapp_agent::folder::Around;
use yapp_agent::job_page::Made;
use yapp_agent::keep::Place;
#[cfg(unix)]
use yapp_agent::level::{self, Level};
use yapp_agent::line::Line;
use yapp_agent::own::Own;
use yapp_agent::settings::{AUTO, MODE};
#[cfg(unix)]
use yapp_agent::{allows, alone, check, claude, config, tab, tools, worker};
use yapp_agent::{connect, draw, look, mcp, place, setup, start, together};

/// Joins your own Claude Code to YAPP, as your agent.
#[derive(Parser)]
#[command(name = "yapp-agent", version)]
struct Cli {
    #[command(subcommand)]
    todo: Todo,
}

#[derive(Subcommand)]
enum Todo {
    /// Set an agent up on this computer: which folder it works in, and what it may do there.
    /// Asks for what isn't given here.
    Setup {
        /// The one folder it works in. Best a clone of its own.
        #[arg(long)]
        folder: Option<PathBuf>,
        /// The address of the YAPP server.
        #[arg(long)]
        server: Option<String>,
        /// The file with the bot's token, that only you can read.
        #[arg(long, value_name = "FILE")]
        token_file: Option<PathBuf>,
        /// The channel it listens and speaks in: its link, from a right click in YAPP.
        #[arg(long)]
        channel: Option<String>,
        /// A command it may run without asking, such as "cargo test *". Can be given again.
        #[arg(long, value_name = "COMMAND")]
        runs: Vec<String>,
    },
    /// Connect this computer to an agent that you made in YAPP, with the line from there. Run it in
    /// the project's folder. After that, `yapp-agent run` starts the agent.
    #[command(hide = true)]
    Connect {
        /// The line's last word, such as yapp.example/K7QM-4M2B
        line: String,
        /// The folder it works in, if it isn't the one you're in.
        #[arg(long)]
        folder: Option<PathBuf>,
        /// The channel it listens and speaks in: its link, from a right click in YAPP.
        #[arg(long)]
        channel: Option<String>,
        /// Keep its token and key in files that only you can read, and not in the keychain. For a
        /// computer where nobody sits. Off a Mac it's always so.
        #[arg(long)]
        keep_in_a_file: bool,
    },
    /// Run an agent that you connected, until you end it with Ctrl+C.
    #[cfg(unix)]
    #[command(hide = true)]
    Run {
        /// Its name, as in @forge-bot. The only one there is, if you name none.
        name: Option<String>,
    },
    /// For the AI tool that `run` starts: passes its calls on.
    #[cfg(unix)]
    #[command(hide = true)]
    Tools {
        #[arg(long)]
        agent: PathBuf,
    },
    /// For `run` and `check`: becomes this program, away from the terminal.
    #[cfg(unix)]
    #[command(hide = true)]
    Alone {
        program: OsString,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Let two agents of yours on this computer ask each other, in the channel they both speak in.
    /// Close their consoles first.
    Together {
        /// Their names, such as "atlas forge".
        first: String,
        second: String,
    },
    /// End that: the agent asks no other any more, and takes no question of one.
    Apart { agent: String },
    /// Choose the page in Docs that each longer job of an agent gets a page inside of, where people
    /// see it grow. Let the agent into it first: yapp-cli agent let-in … --write. Close its console
    /// first, too.
    PagesIn {
        agent: String,
        /// The page's id, or a link that ends in it.
        #[arg(required_unless_present = "nowhere")]
        page: Option<String>,
        /// Its jobs make no page.
        #[arg(long, conflicts_with = "page")]
        nowhere: bool,
        /// Also for what you ask in a channel or a chat that isn't for everybody. People who can't
        /// read that can then read it in the page.
        #[arg(long, conflicts_with = "nowhere")]
        from_closed: bool,
    },
    /// Whether the jobs of an agent that you connected may have tabs in its channel, for everybody
    /// there to read: the plan, and the names of the files that change. End the agent first.
    #[cfg(unix)]
    #[command(hide = true)]
    Tabs {
        agent: String,
        /// Where whoever manages the channel allows them. That's how it is at first.
        #[arg(long, required_unless_present = "off")]
        on: bool,
        /// None, whatever the channel says. No name of a file goes there.
        #[arg(long, conflicts_with = "on")]
        off: bool,
    },
    /// Try the walls around the AI on this computer, with your own Claude Code, once for each of
    /// its versions. It takes a minute or two and a little of your plan. It says "clean", what
    /// gave way, or what couldn't be tried.
    #[cfg(unix)]
    Check {
        /// Try them for the agents that you connected, which `run` starts.
        #[arg(long, hide = true)]
        connected: bool,
        /// Try them for those of these that are Builders. Their walls are others.
        #[arg(long, hide = true, conflicts_with = "connected")]
        builder: bool,
    },
    /// How much an agent that you connected may do on this computer. End it first.
    #[cfg(unix)]
    #[command(hide = true)]
    Level {
        agent: String,
        /// It works freely in its folder, and asks you here before anything outside it.
        #[arg(long, required_unless_present = "careful")]
        builder: bool,
        /// Its folder alone, and no internet.
        #[arg(long, conflicts_with = "builder")]
        careful: bool,
    },
    /// The models that you can choose from in YAPP with an order, the usual one first. Name none, and
    /// it says which there are. End the agent before you change them.
    #[cfg(unix)]
    #[command(hide = true)]
    Models {
        agent: String,
        /// As they're called here, such as "opus haiku".
        ids: Vec<String>,
        /// Nothing to choose: it takes your AI tool's own.
        #[arg(long, conflicts_with = "ids")]
        none: bool,
    },
    /// How hard one of those models may think at most. An order can ask for that or less. Name no level,
    /// and it says which there are. End the agent before you change it.
    #[cfg(unix)]
    #[command(hide = true)]
    Effort {
        agent: String,
        /// Its id, such as "opus".
        model: String,
        /// The most there may be, such as "high".
        most: Option<String>,
        /// What it takes when you choose nothing. Without it, the most.
        #[arg(long, requires = "most")]
        usual: Option<String>,
        /// Nothing to choose: it thinks as your AI tool has it.
        #[arg(long, conflicts_with = "most")]
        none: bool,
    },
    /// Which of those models is Fast, for what's small, and which is Deep, for what's hard. Name
    /// neither, and it asks you. End the agent first.
    #[cfg(unix)]
    #[command(hide = true)]
    Picks {
        agent: String,
        #[arg(long)]
        fast: Option<String>,
        #[arg(long)]
        deep: Option<String>,
        /// Neither.
        #[arg(long, conflicts_with_all = ["fast", "deep"])]
        none: bool,
    },
    /// What you call this computer, for you alone to read in YAPP. End the agent first.
    #[cfg(unix)]
    #[command(hide = true)]
    Computer {
        agent: String,
        #[arg(required_unless_present = "none")]
        name: Option<String>,
        #[arg(long, conflicts_with = "name")]
        none: bool,
    },
    /// Before you run, commit or push what an agent made: list what could start a program or steer
    /// a tool for you. Git folders further down, links that lead out, and changes in files such as
    /// .github, .vscode and CLAUDE.md. It changes nothing.
    Look {
        /// The agent's folder. The one you're in, if you name none.
        folder: Option<PathBuf>,
    },
    /// For `check`: tries the walls from the inside.
    #[cfg(unix)]
    #[command(hide = true)]
    Probe,
    /// For `check`: Claude Code's hook in it.
    #[cfg(unix)]
    #[command(hide = true)]
    CheckHook {
        #[arg(long)]
        agent: PathBuf,
        #[arg(long)]
        builder: bool,
    },
    /// For `check`: a program with a made-up secret, for as long as somebody holds its input.
    #[cfg(unix)]
    #[command(hide = true)]
    StandIn,
    /// For `mcp`: draws the SVG on its input as a PNG file.
    #[command(hide = true)]
    Draw,
    /// For the script `start`: look around, and write the settings anew.
    #[command(hide = true)]
    Prepare {
        #[arg(long)]
        agent: PathBuf,
        /// The Claude Code that starts after it.
        #[arg(long)]
        claude: PathBuf,
        /// `auto`, if its person wrote `start --auto`.
        #[arg(long, default_value = MODE, value_parser = [MODE, AUTO])]
        mode: String,
    },
    /// For Claude Code: the MCP server it starts.
    #[command(hide = true)]
    Mcp {
        #[arg(long)]
        agent: PathBuf,
    },
}

async fn run(todo: Todo) -> Result<ExitCode> {
    match todo {
        Todo::Setup {
            folder,
            server,
            token_file,
            channel,
            runs,
        } => {
            let said = setup::Said {
                folder,
                server,
                token_file,
                channel,
                runs,
            };
            let mut talk = setup::Talk {
                input: stdin().lock(),
                out: stdout(),
            };
            setup::run(said, &Own::of_all()?, &mut talk).await?;
        }
        Todo::Together { first, second } => {
            let mut talk = setup::Talk {
                input: stdin().lock(),
                out: stdout(),
            };
            together::join(&Own::of_all()?, [&first, &second], &mut talk).await?;
        }
        Todo::Apart { agent } => {
            println!("{}", together::part(&Own::of_all()?, &agent)?);
        }
        Todo::Connect {
            line,
            folder,
            channel,
            keep_in_a_file,
        } => {
            let said = connect::Said {
                line: Line::read(&line)?,
                folder: folder.unwrap_or_else(|| PathBuf::from(".")),
                channel,
                secrets: match keep_in_a_file {
                    true => Place::File,
                    false => Place::usual(),
                },
            };
            let mut talk = setup::Talk {
                input: stdin().lock(),
                out: stdout(),
            };
            connect::run(said, &Own::of_all()?, &mut talk).await?;
        }
        Todo::PagesIn {
            agent,
            page,
            nowhere: _,
            from_closed,
        } => match page {
            Some(page) => {
                let mut talk = setup::Talk {
                    input: stdin().lock(),
                    out: stdout(),
                };
                place::choose(&Own::of_all()?, &agent, &page, from_closed, &mut talk).await?;
            }
            None => println!("{}", place::nowhere(&Own::of_all()?, &agent)?),
        },
        #[cfg(unix)]
        Todo::Tabs { agent, on, off: _ } => println!("{}", tab::may(&Own::of_all()?, &agent, on)?),
        Todo::Draw => draw::run().map_err(anyhow::Error::msg)?,
        Todo::Prepare {
            agent,
            claude,
            mode,
        } => {
            let own = Own::at(agent);
            let path = std::env::var_os("PATH");
            let programs = start::Programs {
                ours: &start::ours()?,
                claude: &claude,
                path: path.as_deref(),
            };
            let around = Around::here(own.all())?;
            // Before anything is written.
            let auto = match mode == AUTO {
                true => Some(tried_for_auto(&own, &around, &programs).await?),
                false => None,
            };
            if let Some(new) = start::prepare(&own, &around, &programs, auto)? {
                eprintln!("{}", terminal_safe(&new));
            }
            if let Some(word) = mcp::word_at_the_start(&own).await {
                eprintln!("{}", terminal_safe(&word));
            }
            if let Some(word) = Made::word_at_the_start(&own) {
                eprintln!("{}", terminal_safe(&word));
            }
            if let Some(word) = place::word_at_the_start(&own, false).await {
                eprintln!("{}", terminal_safe(&word));
            }
            #[cfg(unix)]
            if let Some(word) = check::word_at_the_start(own.all(), &claude).await {
                eprintln!("{}", terminal_safe(&word));
            }
        }
        Todo::Mcp { agent } => return mcp::run(agent).await,
        #[cfg(unix)]
        Todo::Run { name } => worker::run(&config::one(&Own::of_all()?, name.as_deref())?).await?,
        #[cfg(unix)]
        Todo::Tools { agent } => tools::pipe(&agent).await?,
        #[cfg(unix)]
        Todo::Alone { program, args } => alone::becomes(&program, &args)?,
        #[cfg(unix)]
        Todo::Level {
            agent,
            builder,
            careful: _,
        } => {
            let level = match builder {
                true => Level::Builder,
                false => Level::Careful,
            };
            let mut talk = setup::Talk {
                input: stdin().lock(),
                out: stdout(),
            };
            level::choose(&Own::of_all()?, &agent, level, &mut talk)?;
        }
        #[cfg(unix)]
        Todo::Models { agent, ids, none } => {
            let mut talk = setup::Talk {
                input: stdin().lock(),
                out: stdout(),
            };
            allows::models(&Own::of_all()?, &agent, &ids, none, &mut talk)?;
        }
        #[cfg(unix)]
        Todo::Effort {
            agent,
            model,
            most,
            usual,
            none,
        } => {
            let mut talk = setup::Talk {
                input: stdin().lock(),
                out: stdout(),
            };
            let said = allows::SaidOfEffort {
                agent: &agent,
                model: &model,
                most: most.as_deref(),
                usual: usual.as_deref(),
                none,
            };
            allows::effort(&Own::of_all()?, &said, &mut talk)?;
        }
        #[cfg(unix)]
        Todo::Picks {
            agent,
            fast,
            deep,
            none,
        } => {
            let mut talk = setup::Talk {
                input: stdin().lock(),
                out: stdout(),
            };
            let said = allows::Picks { fast, deep };
            allows::picks(&Own::of_all()?, &agent, said, none, &mut talk)?;
        }
        #[cfg(unix)]
        Todo::Computer {
            agent,
            name,
            none: _,
        } => {
            let mut talk = setup::Talk {
                input: stdin().lock(),
                out: stdout(),
            };
            allows::computer(&Own::of_all()?, &agent, name.as_deref(), &mut talk)?;
        }
        #[cfg(unix)]
        Todo::Check { connected, builder } => {
            let way = match (connected, builder) {
                (_, true) => Way::Builder,
                (true, false) => Way::Connected,
                (false, false) => Way::Console,
            };
            return check::run(way, &Own::of_all()?, &mut stdout()).await;
        }
        Todo::Look { folder } => {
            let folder = folder.unwrap_or_else(|| PathBuf::from("."));
            return look::run(&folder, &mut stdout());
        }
        #[cfg(unix)]
        Todo::Probe => {
            println!("{}", check::probe::run()?);
            if let Some(said) = check::answers::probe()? {
                println!("{said}");
            }
        }
        #[cfg(unix)]
        Todo::CheckHook { agent, builder } => check::hook::run(&Own::at(agent), builder).await?,
        #[cfg(unix)]
        Todo::StandIn => {
            std::io::copy(&mut stdin().lock(), &mut std::io::sink())?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The Claude Code whose walls held here, all that count in Auto.
#[cfg(unix)]
async fn tried_for_auto(own: &Own, around: &Around, with: &start::Programs<'_>) -> Result<Version> {
    // Asking for its version starts it.
    start::place(own, around, with)?;
    let version = claude::version(with.claude, own.all()).await?;
    if let Some(word) = check::for_auto(own.all(), version, &around.sign_ins())? {
        eprintln!("{}", terminal_safe(&word));
    }
    Ok(version)
}

#[cfg(not(unix))]
async fn tried_for_auto(_: &Own, _: &Around, _: &start::Programs<'_>) -> Result<Version> {
    anyhow::bail!("Auto isn't there on Windows: nothing holds a command back here")
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let done = run(Cli::parse().todo).await;
    done.unwrap_or_else(|e| {
        // It can hold words of a server or of a file.
        eprintln!("{}", terminal_safe(&format!("{e:#}")));
        ExitCode::FAILURE
    })
}
