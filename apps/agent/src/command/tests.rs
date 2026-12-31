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

    fn by(&self, path: &str, command: &str) -> Does {
        let here = Here {
            folder: &self.folder,
            at: &self.folder,
            path: Some(OsStr::new(path)),
        };
        does(command, here)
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
        "tail -n +5 index.html | wc -l",
        "grep -rn \"a b*\" . 2>/dev/null | head -n5",
        "grep -A3 -ie out ideas.txt || echo 'nothing > here; rm x'",
        "for f in ideas.txt sub\ndo\n  ls $f\ndone\n",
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
    ] {
        assert_eq!(shop.by(path, "ls"), Does::Unclear, "{path}");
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
        ("rm -rf sub; touch a", changes(&["a"], &["sub"])),
        (
            "for f in a b; do rm \"$f\"; done",
            changes(&[], &["a", "b"]),
        ),
    ] {
        assert_eq!(shop.does(command), does, "{command}");
    }
    for command in [
        "rm ../secret.txt",
        "rm out",
        "rm *",
        "rm \"$X\"",
        "rm a -r",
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
            // The second one that anybody was asked about.
            format!(
                "{chrome} --headless --screenshot=\"$TMPDIR/a.png\" file://$PWD/index.html \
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
        (
            "/Applications/../tmp/Notes.app/x".into(),
            starts(named("/Applications/../tmp/Notes.app/x"), false),
        ),
        (
            "/tmp/Notes.app/x".into(),
            starts(named("/tmp/Notes.app/x"), false),
        ),
    ] {
        assert_eq!(shop.does(&command), does, "{command}");
    }
    assert_eq!(shop.does("\"$X\" ls"), Does::Unclear);
    assert_eq!(shop.does("$X ls"), Does::Unclear);
}
