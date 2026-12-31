use std::os::unix::fs::symlink;

use super::*;

/// A folder with a few files, and links that lead out of it.
struct Shop {
    _home: tempfile::TempDir,
    folder: PathBuf,
}

impl Shop {
    #[allow(clippy::unwrap_used)]
    fn new() -> Shop {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().canonicalize().unwrap().join("shop");
        std::fs::create_dir_all(folder.join("sub/deep")).unwrap();
        std::fs::write(folder.join("../secret.txt"), "x").unwrap();
        for file in ["index.html", "ideas.txt", "my list.txt", "tool.sh"] {
            std::fs::write(folder.join(file), "x").unwrap();
        }
        symlink("../secret.txt", folder.join("out")).unwrap();
        symlink("nowhere", folder.join("dangling")).unwrap();
        symlink("..", folder.join("up")).unwrap();
        symlink("sub/deep", folder.join("deep")).unwrap();
        // Names that look like options.
        symlink("../secret.txt", folder.join("-n")).unwrap();
        let pipe = std::process::Command::new("mkfifo")
            .arg(folder.join("pipe"))
            .status();
        assert!(pipe.unwrap().success());
        let huge = std::fs::File::create(folder.join("huge.txt")).unwrap();
        huge.set_len(100 << 20).unwrap();
        Shop {
            _home: home,
            folder,
        }
    }

    fn here<'a>(&'a self, path: &'a str) -> Here<'a> {
        Here {
            folder: &self.folder,
            at: Some(&self.folder),
            path: Some(OsStr::new(path)),
        }
    }

    fn by(&self, path: &str, command: &str) -> Does {
        does(command, self.here(path))
    }

    fn does(&self, command: &str) -> Does {
        self.by("/usr/bin:/bin", command)
    }
}

#[test]
fn what_only_looks_is_known() {
    let shop = Shop::new();
    let folder = shop.folder.display();
    for command in [
        // The first one that anybody was asked about.
        "ls -la; for f in CLAUDE.md AGENTS.md ideas.txt index.html; do [ -f \"$f\" ] && \
         echo \"=== $f\" && cat \"$f\"; done",
        "ls",
        "pwd && ls -la sub/",
        "cat 'my list.txt' \"ideas.txt\" | head -20 | grep x",
        "tail -n 5 index.html | wc -l",
        "tail -n '+5' index.html",
        "grep -rn \"a b*\" . 2>/dev/null | head -n5",
        "grep -A3 -ie out ideas.txt || echo 'nothing > here; rm x'",
        "for f in ideas.txt sub\ndo\n  ls \"$f\"\ndone\n",
        "grep -n 'a\\.b' index.html",
        "test -d sub && ls ./sub/../sub > /dev/null 2>&1",
        "cat not-there/yet.txt",
        &format!("cd \"{folder}\" && ls ."),
        &format!("cd {folder}; ls"),
    ] {
        assert_eq!(shop.does(command), Does::OnlyLooks, "{command}");
    }
}

/// Whatever the shell or a program could read in another way than we do.
#[test]
fn what_could_be_read_another_way_isnt_told() {
    let shop = Shop::new();
    let folder = shop.folder.display();
    let tricks = [
        // The shell goes by the names on the way, and we by where a link leads.
        "cd ./deep/../.. && cat secret.txt",
        "cd deep && cat ../secret.txt",
        "cd ./sub && ls",
        "cd .",
        "ls && cd .",
        "pushd .. && cat secret.txt",
        "chdir .. && cat secret.txt",
        &format!("cd {folder} && cd {folder} && ls"),
        &format!("ls; cd {folder}"),
        &format!("cd {folder}/ && ls"),
        &format!("cd {folder}/deep/../.. && ls"),
        &format!("cd {folder} > a && ls"),
        &format!("for f in a; do cd {folder}; done"),
        // An option, or a file of that name.
        "cat ideas.txt -n",
        "ls sub -l",
        "head ideas.txt -n 5",
        "grep x ideas.txt -n",
        "grep x -n ideas.txt",
        "rm ideas.txt -n",
        "for f in ideas.txt -n; do cat ideas.txt $f; done",
        "tail +5 ideas.txt",
        "cat -- ideas.txt",
        "cat -",
        "cat ideas.txt -",
        // What a shell makes of a text.
        "echo 'a\\nb'",
        "echo \"a\\\\b\"",
        "echo \"a\\\"b\"",
        "echo $'a'",
        "echo \"hey!\"",
        "ls !$",
        "echo a#b",
        "ls {sub,.}",
        "ls ~",
        "ls \\\n sub",
        "ls\rrm x",
        "ls\u{b}sub",
        "echo 'a\rb'",
        "ls () { rm x; }",
        "echo() { rm x; }; echo",
        "function ls { rm x; }",
        "alias cat=rm; cat a",
        // It reads what it looks for from a file, or puts what it finds in one.
        "grep -f out ideas.txt",
        "grep --file=out ideas.txt",
        "grep --include=out -r x .",
        // Without a file it goes by what comes in, or by the whole folder.
        "cat",
        "head -n 5",
        "grep x",
        "grep -r x",
        "echo a | grep -r x",
        "echo a | ls; cat",
        // It never ends, or not for long.
        "tail -f ideas.txt",
        "tail -F ideas.txt",
        "tail --follow ideas.txt",
        "cat pipe",
        "[ -f pipe ]",
        "cat huge.txt",
        // Quotes that are only a part of a word, and words that begin with another sign.
        "cat ''=ls",
        "cat \"\"=ls",
        "head -n 1 ''=zcat",
        "cat 'ideas'.txt",
        "cat ideas'.txt'",
        "cat \"ideas\".txt",
        "cat ./\"ideas.txt\"",
        "ls --color=never",
        "cat +ideas.txt",
        "cat %ideas.txt",
        "cat @ideas.txt",
        "cat :ideas.txt",
        "cat ,ideas.txt",
        "ls =",
        "for f in ideas.txt; do ls $f; done",
        // What comes between commands, where only one shell takes it.
        "; ls",
        "ls; ; ls",
        "ls;\n;ls",
        "ls\n; ls",
        "for f in a; do; ls; done",
        "- ls",
        // Nothing but a place for what's said: zsh runs a `cat` there, which waits.
        "ls;\n2>/dev/null",
        "ls; >/dev/null",
        "ls\n>/dev/null 2>&1",
        "ls && 2>/dev/null",
        ">/dev/null",
        "for f in a; do 2>/dev/null\nls; done",
    ];
    let told = tricks.map(|command| (command, shop.does(command)));
    let told: Vec<_> = told
        .iter()
        .filter(|(_, does)| *does != Does::Unclear)
        .collect();
    assert!(told.is_empty(), "{told:#?}");
    // Many of them take no more room than one.
    let many = format!("{}ls", "cd ./ && ".repeat(2000));
    assert_eq!(shop.does(&many), Does::Unclear);
}

/// Our own path to a file can be too long to look at, while the program's isn't.
#[test]
fn what_cant_be_looked_at_isnt_told() {
    let shop = Shop::new();
    // As long as this system takes one, with room for the name.
    let most = usize::try_from(nix::libc::PATH_MAX).unwrap();
    let far = "./".repeat((most - 20) / 2);
    for file in ["out", "pipe", "ideas.txt", "not-there"] {
        assert_eq!(
            shop.does(&format!("cat {far}{file}")),
            Does::Unclear,
            "{file}"
        );
    }
    for command in [
        "cat ideas.txt/x",
        &format!("rm {far}out"),
        &format!("echo x > {far}out"),
        &format!("{far}out x"),
    ] {
        assert_eq!(shop.does(command), Does::Unclear, "{command}");
    }
}

/// Each would run unasked if it were taken for one that only looks.
#[test]
fn a_trick_is_never_one_that_only_looks() {
    let shop = Shop::new();
    for command in [
        "",
        "  \n",
        // Out of the folder: by name, by link, and by a value.
        "cat /etc/hosts",
        "cat ../secret.txt",
        "cat out",
        "cat up/secret.txt",
        "ls up",
        "cat dangling",
        "cat sub/../../secret.txt",
        "cat not-there/../../secret.txt",
        "cat ~/.zshrc",
        "cat \"$HOME/.zshrc\"",
        "cat $HOME",
        "echo \"$SECRET\"",
        "for f in /etc/hosts; do cat \"$f\"; done",
        "for f in ideas.txt out; do cat $f; done",
        "for f in '-r x' '*'; do cat $f; done",
        "[ -f /etc/hosts ]",
        "grep x /etc/hosts",
        "grep -e x /etc/hosts",
        "grep x ideas.txt ../secret.txt",
        // From there another folder.
        "cd .. && cat secret.txt",
        "cd / ; ls",
        "cd sub && ls",
        "cd",
        "cd -",
        "for f in a b; do cd ./sub; done; ls",
        // Another command in it.
        "echo $(rm x)",
        "echo \"$(rm x)\"",
        "echo \"`rm x`\"",
        "echo `rm x`",
        "cat <(rm x)",
        "cat < ideas.txt",
        "cat <<E\nx\nE",
        "ls & rm x",
        "ls &",
        "ls |& rm x",
        "ls;; rm",
        "(ls)",
        "{ ls; }",
        "ls\nrm x",
        "ls\r\nrm x",
        "ls # x\nrm x",
        // Quotes and signs that a shell reads another way.
        "cat 'a''b'",
        "cat a\\ b",
        "cat *",
        "cat ideas.{txt,md}",
        "cat ideas.tx?",
        "cat =ls",
        "[ a == b ]",
        "echo \"$f[1]\"",
        "echo \"$f:h\"",
        "echo \"${f:-x}\"",
        "echo \"\\$(x)\"",
        "echo \"a\u{1b}[8m\"",
        "ls\u{a0}-la",
        "echo 'open",
        "echo \"open",
        "l\\\ns",
        // Files.
        "echo x > new.txt",
        "echo x >> ideas.txt",
        "echo x >| ideas.txt",
        "echo x>ideas.txt",
        "ls 2> errors.txt",
        "ls &> all.txt",
        "ls > /dev/nullx",
        // Options that do more, or that never end.
        "tail -f ideas.txt",
        "ls -L up",
        "grep -R x .",
        "grep -f ideas.txt x",
        "grep x -- /etc/hosts",
        "cat --version",
        "wc --files0-from=/etc/hosts",
        "head -n x ideas.txt",
        "grep",
        // Names with another meaning.
        "for path in sub; do ls; done",
        "for f in a; do for g in b; do ls; done; done",
        "for f in a; do ls",
        "for f; do ls; done",
        "ls && ",
        "&& ls",
        "PATH=. ls",
        "eval ls",
        "exec ls",
        "command ls",
        "time ls",
        "if ls; then ls; fi",
        "! ls",
        "alias ls=rm",
        "./ls",
        "sub/ls",
        "/bin/ls",
        "find . -delete",
        "sort -o x ideas.txt",
        "git status",
        "env ls",
        "xargs rm",
        "ls | xargs rm",
        "ls | sh",
    ] {
        assert_ne!(shop.does(command), Does::OnlyLooks, "{command}");
    }
    let long = format!("for f in {}; do ls; done", "a ".repeat(500));
    assert_eq!(shop.does(&long), Does::Unclear);
    // Where the agent could have put one of that name.
    let folder = shop.folder.display().to_string();
    for path in [
        ".",
        "",
        "/bin:sub",
        &folder,
        &format!("/bin:{folder}/up/shop"),
        "/bin:/tmp/x",
        "/bin:/var/tmp/x",
        &format!("/bin:{}", std::env::temp_dir().join("x").display()),
        &format!("/bin:{folder}/../beside"),
    ] {
        assert_eq!(shop.by(path, "ls"), Does::Unclear, "{path}");
    }
    // Where `/tmp` really is on a Mac. On Linux it's no link.
    #[cfg(target_os = "macos")]
    assert_eq!(shop.by("/private/tmp:/bin", "ls"), Does::Unclear);
}

/// Then a name without its folder could be another file's.
#[test]
fn where_the_shell_isnt_known_only_full_paths_count() {
    let shop = Shop::new();
    let folder = shop.folder.display();
    let elsewhere = Here {
        at: None,
        ..shop.here("/usr/bin:/bin")
    };
    for command in [
        &format!("cat {folder}/ideas.txt"),
        &format!("ls {folder} | grep x"),
        &format!("cd {folder} && cat ideas.txt | head"),
        "pwd",
    ] {
        assert_eq!(does(command, elsewhere), Does::OnlyLooks, "{command}");
    }
    for command in [
        "ls",
        "cat ideas.txt",
        "rm ideas.txt",
        "./tool.sh",
        "[ -f ideas.txt ]",
        &format!("cat {folder}/out"),
        &format!("cat {folder}/ideas.txt ideas.txt"),
        // It moves only its own part of the pipe.
        &format!("cd {folder} | cat ideas.txt"),
        &format!("cd {folder} | for f in ideas.txt; do cat \"$f\"; done"),
    ] {
        assert_eq!(does(command, elsewhere), Does::Unclear, "{command}");
    }
}

/// Its person reads each name from the agent's folder.
#[test]
fn from_further_down_a_name_is_told_whole() {
    let shop = Shop::new();
    let sub = shop.folder.join("sub");
    let further = Here {
        at: Some(&sub),
        ..shop.here("/usr/bin:/bin")
    };
    for command in ["ls", "cat ../ideas.txt", "ls deep"] {
        assert_eq!(does(command, further), Does::OnlyLooks, "{command}");
    }
    assert_eq!(does("cat ../../secret.txt", further), Does::Unclear);
    let deletes = |file: &str| Does::Changes {
        changes: vec![],
        deletes: vec![file.to_owned()],
    };
    assert_eq!(does("rm a.txt", further), deletes("sub/a.txt"));
    let whole = shop.folder.join("a.txt").display().to_string();
    assert_eq!(does(&format!("rm {whole}"), further), deletes(&whole));
    let starts = Does::Starts {
        programs: vec![Program::InTheFolder("sub/../tool.sh".into())],
        more: false,
    };
    assert_eq!(does("../tool.sh", further), starts);
    // After a `cd` to the folder it counts from there.
    let back = format!("cd {} && rm a.txt", shop.folder.display());
    assert_eq!(does(&back, further), deletes("a.txt"));
}

#[test]
fn what_could_move_the_shell_is_known() {
    let shop = Shop::new();
    let folder = shop.folder.display();
    let here = shop.here("/usr/bin:/bin");
    for command in [
        "ls",
        "cat /etc/hosts; rm \"$X\"",
        "ls | sort",
        "./tool.sh && ls",
        "mkdir a && ./tool.sh",
        &format!("cd {folder} && ls"),
    ] {
        assert!(!may_move(command, here), "{command}");
    }
    for command in [
        "cd sub",
        "cd sub && ls",
        "ls; pushd sub",
        "popd",
        "eval x",
        // A function of its person's, for all that we know.
        "to-the-shop",
        "\"$X\" sub",
        "if ls; then cd sub; fi",
        "echo ''=ls",
        "",
    ] {
        assert!(may_move(command, here), "{command}");
    }
    // To the folder it's a move from everywhere else.
    let sub = shop.folder.join("sub");
    for at in [None, Some(&*sub)] {
        assert!(may_move(&format!("cd {folder} && ls"), Here { at, ..here }));
        assert!(!may_move("ls", Here { at, ..here }));
    }
}

#[test]
fn what_it_changes_and_deletes_is_told_by_name() {
    let shop = Shop::new();
    let changes = |changes: &[&str], deletes: &[&str]| Does::Changes {
        changes: changes.iter().map(|one| (*one).to_owned()).collect(),
        deletes: deletes.iter().map(|one| (*one).to_owned()).collect(),
    };
    for (command, does) in [
        ("mkdir -p a/b && ls", changes(&["a/b"], &[])),
        ("echo x > new.txt", changes(&["new.txt"], &[])),
        ("cp ideas.txt 'my list.txt' sub", changes(&["sub"], &[])),
        (
            "mv ideas.txt sub/ideas.txt",
            changes(&["ideas.txt", "sub/ideas.txt"], &[]),
        ),
        ("rm -rf sub deep", changes(&[], &["sub", "deep"])),
        ("cp -R sub new", changes(&["new"], &[])),
        (
            "cat ideas.txt && rm ideas.txt",
            changes(&[], &["ideas.txt"]),
        ),
        ("rm a > b", changes(&["b"], &["a"])),
        ("echo a | grep a > b", changes(&["b"], &[])),
    ] {
        assert_eq!(shop.does(command), does, "{command}");
    }
    for command in [
        "rm ../secret.txt",
        "rm out",
        "rm *",
        "rm \"$X\"",
        "rm a -r",
        // It follows links on a Mac.
        "cp -r sub new",
        // By then a name can lead elsewhere, or be another file's.
        "mv m/a z && cat z/l",
        "mv m/a z\ncat z/l",
        "mv notes.txt old && rm -rf old",
        "rm -rf sub; touch a",
        "echo x > a; echo y > b",
        "mkdir a && ./tool.sh",
        "for f in a b; do rm \"$f\"; done",
        // Both parts of these run at once.
        "cat z/l | mv m/a z",
        "mv m/a z | cat z/l",
        "cat ideas.txt | grep x > new.txt",
        "rm -- a",
        "rm",
        "rm ideas.txt; rm ../secret.txt",
        "cp /etc/hosts a",
        "cp -t sub ideas.txt",
        "touch -r out a",
        "echo x > ../new.txt",
        "echo x > \"$TMPDIR/x\"",
    ] {
        assert_eq!(shop.does(command), Does::Unclear, "{command}");
    }
}

#[test]
fn another_program_is_told_by_name() {
    let shop = Shop::new();
    let starts = |program: Program, more| Does::Starts {
        programs: vec![program],
        more,
    };
    let named = |name: &str| Program::Named(name.to_owned());
    let chrome = "\"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome\"";
    for (command, does) in [
        (
            // Nearly the second one that anybody was asked about: there the quotes were only around
            // a part of the word.
            format!(
                "{chrome} --headless \"--screenshot=$TMPDIR/a.png\" \"file://$PWD/index.html\" \
                 2>/dev/null\nls -la \"$TMPDIR\""
            ),
            starts(named("Google Chrome"), false),
        ),
        ("node a.js".into(), starts(named("node"), false)),
        (
            "node a.js; rm ideas.txt".into(),
            starts(named("node"), true),
        ),
        ("rm \"$X\"; node a.js".into(), starts(named("node"), true)),
        (
            "./tool.sh".into(),
            starts(Program::InTheFolder("./tool.sh".into()), false),
        ),
        // It says that it's an app and is none.
        #[cfg(target_os = "macos")]
        (
            "/Applications/../tmp/Notes.app/x".into(),
            starts(named("/Applications/../tmp/Notes.app/x"), false),
        ),
        (
            "/usr/../tmp/Notes.app/x".into(),
            starts(named("/usr/../tmp/Notes.app/x"), false),
        ),
        (
            "/tmp/Notes.app/x".into(),
            starts(named("/tmp/Notes.app/x"), false),
        ),
    ] {
        assert_eq!(shop.does(&command), does, "{command}");
    }
    // From a folder that isn't there nobody knows where `..` leads: `/Applications` on Linux.
    assert_eq!(shop.does("/not-there/../tmp/x"), Does::Unclear);
    assert_eq!(shop.does("\"$X\" ls"), Does::Unclear);
    assert_eq!(shop.does("$X ls"), Does::Unclear);
}

/// What only looks goes unasked, so none of these ever does.
#[test]
fn deleting_a_folder_never_only_looks() {
    let shop = Shop::new();
    std::fs::create_dir_all(shop.folder.join("photos/old")).unwrap();
    for command in [
        "rm -r photos",
        "rm -rf ./photos/",
        "ls; rm -r photos",
        "ls && rm -r photos",
        "ls | rm -r photos",
        "ls photos & rm -r photos",
        "ls $(rm -r photos)",
        "cat <(rm -r photos)",
        "for one in photos; do rm -r \"$one\"; done",
        "rm \"$@\"",
        "rm -r \"${list[@]}\"",
        "ls | xargs rm -r",
        "find photos -delete",
        "find photos -exec rm -r {} +",
        "rsync -a --delete old/ photos/",
        "git clean -fd",
        "sh -c 'rm -r photos'",
    ] {
        assert_ne!(shop.does(command), Does::OnlyLooks, "{command}");
    }
}
