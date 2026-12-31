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
        "cmp ideas.txt index.html && diff -u -U 3 ideas.txt 'my list.txt'",
        "comm -12 ideas.txt index.html; cksum ideas.txt",
        "du -sh sub; basename ../a/b.txt .txt; dirname /etc/hosts",
        // As the real one sent them.
        "ls -l && cat ideas.txt",
        "cat tool.sh ideas.txt",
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
        // It compares what's in folders too, and there a link can lead out.
        "diff sub deep",
        "diff ideas.txt sub",
        "diff ideas.txt out",
        "cmp out ideas.txt",
        "cmp ideas.txt pipe",
        "cmp ideas.txt",
        "cmp ideas.txt - ",
        "diff ideas.txt index.html sub",
        "diff -r sub deep",
        "diff -l ideas.txt index.html",
        "diff --to-file=/etc/hosts ideas.txt",
        "comm ideas.txt ../secret.txt",
        "uniq ideas.txt new.txt",
        "shasum -c ideas.txt",
        "du -L sub",
        "du -I x sub",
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
    let starts = Does::Partly {
        changes: vec![],
        deletes: vec![],
        programs: vec![Program::InTheFolder("sub/../tool.sh".into())],
        unclear: vec![],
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
        // As the real one sent it: what's made there leads nowhere else.
        (
            "cp -n ideas.txt new.txt && ls -l new.txt && cmp ideas.txt new.txt",
            changes(&["new.txt"], &[]),
        ),
        ("rm -rf sub; touch a", changes(&["a"], &["sub"])),
        ("rm -rf sub && mkdir sub", changes(&["sub"], &["sub"])),
        ("rm -v ideas.txt | tail -1", changes(&[], &["ideas.txt"])),
        ("echo x > a; echo y > b", changes(&["a", "b"], &[])),
        ("mkdir a && cp ideas.txt a/b", changes(&["a", "a/b"], &[])),
        (
            "cat ideas.txt | grep x > new.txt",
            changes(&["new.txt"], &[]),
        ),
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
        // It follows links on a Mac.
        "cp -r sub new",
        // Both parts of these run at once.
        "cat z/l | mv m/a z",
        "mv m/a z | cat z/l",
        "cp -R m z | cat z/l",
        "rm -- a",
        "rm",
        "cp /etc/hosts a",
        "cp -t sub ideas.txt",
        "touch -r out a",
        "echo x > ../new.txt",
        "echo x > \"$TMPDIR/x\"",
    ] {
        assert_eq!(shop.does(command), Does::Unclear, "{command}");
    }
}

/// What's known is told, and what isn't by its name.
#[test]
fn a_part_that_isnt_clear_takes_nothing_from_the_others() {
    let shop = Shop::new();
    let all = |all: &[&str]| all.iter().map(|one| (*one).to_owned()).collect::<Vec<_>>();
    for (command, changes, deletes, programs, unclear) in [
        // By then a name can lead elsewhere, or be another file's.
        (
            "mv m/a z && cat z/l",
            &["m/a", "z"][..],
            &[][..],
            &[][..],
            &["cat"][..],
        ),
        ("mv m/a z\ncat z/l", &["m/a", "z"], &[], &[], &["cat"]),
        ("cp -a m z && cat z/l", &["z"], &[], &[], &["cat"]),
        ("cp -R m z && cat z/l", &["z"], &[], &[], &["cat"]),
        ("mv a b && rm -rf b", &["a", "b"], &[], &[], &["rm"]),
        ("mv a b && echo x > c", &["a", "b"], &[], &[], &["echo"]),
        ("cp ideas.txt a && cat out", &["a"], &[], &[], &["cat"]),
        (
            "rm ideas.txt; rm ../secret.txt",
            &[],
            &["ideas.txt"],
            &[],
            &["rm"],
        ),
        ("cp ideas.txt a && node a", &["a"], &[], &["node"], &[]),
        ("node a > b", &["b"], &[], &["node"], &[]),
        ("node a; cp ideas.txt b", &[], &[], &["node"], &["cp"]),
        // At once, so nobody knows what the name says by then.
        ("cp ideas.txt a | node b", &[], &[], &["node"], &["cp"]),
        ("rm -rf . | foo", &[], &[], &["foo"], &["rm"]),
        ("rm -rf . | cat a | foo", &[], &[], &["foo"], &["rm", "cat"]),
    ] {
        let does = Does::Partly {
            changes: all(changes),
            deletes: all(deletes),
            programs: all(programs).into_iter().map(Program::Named).collect(),
            unclear: all(unclear),
        };
        assert_eq!(shop.does(command), does, "{command}");
    }
}

#[test]
fn another_program_is_told_by_name() {
    let shop = Shop::new();
    let starts = |program: Program, unclear: &[&str]| Does::Partly {
        changes: vec![],
        deletes: vec![],
        programs: vec![program],
        unclear: unclear.iter().map(|one| (*one).to_owned()).collect(),
    };
    let named = |name: &str| Program::Named(name.to_owned());
    let tool = |name: &str, to| Program::Tool {
        name: name.to_owned(),
        to,
    };
    let chrome = "\"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome\"";
    for (command, does) in [
        (
            // Nearly the second one that anybody was asked about: there the quotes were only around
            // a part of the word.
            format!(
                "{chrome} --headless \"--screenshot=$TMPDIR/a.png\" \"file://$PWD/index.html\" \
                 2>/dev/null\nls -la \"$TMPDIR\""
            ),
            starts(named("Google Chrome"), &["ls"]),
        ),
        ("node a.js".into(), starts(named("node"), &[])),
        // As one says it who builds something.
        (
            "npm test 2>&1 | tail -20".into(),
            starts(tool("npm", Use::Tests), &[]),
        ),
        (
            "node --test && ls -la".into(),
            starts(tool("node", Use::Tests), &[]),
        ),
        (
            "git diff --stat; git diff".into(),
            starts(tool("git", Use::Looks), &[]),
        ),
        (
            "node a.js; rm ideas.txt".into(),
            starts(named("node"), &["rm"]),
        ),
        (
            "rm \"$X\"; node a.js".into(),
            starts(named("node"), &["rm"]),
        ),
        (
            "./tool.sh".into(),
            starts(Program::InTheFolder("./tool.sh".into()), &[]),
        ),
        // It says that it's an app and is none.
        #[cfg(target_os = "macos")]
        (
            "/Applications/../tmp/Notes.app/x".into(),
            starts(named("/Applications/../tmp/Notes.app/x"), &[]),
        ),
        (
            "/usr/../tmp/Notes.app/x".into(),
            starts(named("/usr/../tmp/Notes.app/x"), &[]),
        ),
        (
            "/tmp/Notes.app/x".into(),
            starts(named("/tmp/Notes.app/x"), &[]),
        ),
    ] {
        assert_eq!(shop.does(&command), does, "{command}");
    }
    // From a folder that isn't there nobody knows where `..` leads: `/Applications` on Linux.
    assert_eq!(shop.does("/not-there/../tmp/x"), Does::Unclear);
    assert_eq!(shop.does("\"$X\" ls"), Does::Unclear);
    assert_eq!(shop.does("$X ls"), Does::Unclear);
}

/// Once a link is gone, and a folder stands where it was, a `..` after it leads elsewhere.
#[test]
fn a_name_isnt_known_once_a_link_on_its_way_is_gone() {
    let shop = Shop::new();
    let folder = &shop.folder;
    std::fs::create_dir_all(folder.join("one/two/three")).unwrap();
    std::fs::create_dir_all(folder.join("box")).unwrap();
    for (link, to) in [
        ("way", "one/two/three"),
        ("box/way", "../one/two/three"),
        ("round", "way/../../x"),
    ] {
        symlink(to, folder.join(link)).unwrap();
    }
    std::fs::write(folder.join("one/x"), "").unwrap();
    // As the disk is now, all these are in the folder.
    for name in ["way/../../x", "box/way/../../x", "round"] {
        assert_eq!(shop.does(&format!("cat {name}")), Does::OnlyLooks, "{name}");
    }
    let partly = |does: Does| match does {
        Does::Partly { unclear, .. } => unclear,
        other => panic!("{other:?}"),
    };
    for (command, isnt) in [
        ("rm way; mkdir way; cat way/../../x", &["mkdir", "cat"][..]),
        (
            "rm way; mkdir way; echo x > way/../../x",
            &["mkdir", "echo"],
        ),
        ("rm way; mkdir way; ls ./way/../../x", &["mkdir", "ls"]),
        (
            "rm way; mkdir way; cp ideas.txt way/../../x",
            &["mkdir", "cp"],
        ),
        ("rm way; mkdir way; rm way/../../x", &["mkdir", "rm"]),
        (
            "rm -r box; mkdir -p box/way; cat box/way/../../../x",
            &["mkdir", "cat"],
        ),
        (
            "rm -r box; mkdir -p box/way; echo x > box/way/../../../x",
            &["mkdir", "echo"],
        ),
        // Through another link, whose way leads over the one that's gone.
        ("rm way; mkdir way; cat round", &["mkdir", "cat"]),
        ("rm way; mkdir way; echo x > round", &["mkdir", "echo"]),
        // What was there is something else by then.
        ("rm way; cat way/x", &["cat"]),
        (
            "for f in way round; do rm way; mkdir way; cat \"$f\"; done",
            &["mkdir", "cat", "rm"],
        ),
    ] {
        assert_eq!(partly(shop.does(command)), isnt, "{command}");
    }
    // At once: whichever comes first.
    for command in ["cat way/../../x | rm way | mkdir way", "rm way | cat round"] {
        assert_eq!(shop.does(command), Does::Unclear, "{command}");
    }
    assert_eq!(
        shop.does("rm way; mkdir way; ./way/../../tool"),
        Does::Unclear
    );
}

/// What's copied into a folder can be written through a link that's in there.
#[test]
fn a_copy_into_a_folder_is_told_only_if_no_link_waits_there() {
    let shop = Shop::new();
    let boxed = shop.folder.join("box");
    std::fs::create_dir_all(boxed.join("sub")).unwrap();
    symlink("/etc/hosts", boxed.join("ideas.txt")).unwrap();
    assert_eq!(shop.does("cp ideas.txt box"), Does::Unclear);
    assert_eq!(shop.does("cp -R sub box"), Does::Unclear);
    let changes = Does::Changes {
        changes: vec!["box".into()],
        deletes: vec![],
    };
    assert_eq!(shop.does("cp index.html box"), changes);
}

/// It says "the project's tests" of those in its folder alone.
#[test]
fn tests_from_elsewhere_arent_the_projects() {
    let shop = Shop::new();
    let named = |name: &str| vec![Program::Named(name.to_owned())];
    for (command, is) in [
        ("node --test /tmp/a.js", named("node")),
        ("node --test ../a.js", named("node")),
        ("node --test out", named("node")),
        ("pytest /tmp/a.py", named("pytest")),
        ("go test example.org/x", named("go")),
        (
            "node --test sub/a.js",
            vec![Program::Tool {
                name: "node".into(),
                to: Use::Tests,
            }],
        ),
    ] {
        let Does::Partly { programs, .. } = shop.does(command) else {
            panic!("{command}");
        };
        assert_eq!(programs, is, "{command}");
    }
}

/// `git` takes a name for a folder if there's one, and runs what lies in it.
#[test]
fn a_push_is_known_only_to_what_is_no_folder() {
    let shop = Shop::new();
    let push = |command: &str| match shop.does(command) {
        Does::Partly { programs, .. } => {
            let is_told = |one: &Program| {
                matches!(
                    one,
                    Program::Tool {
                        to: Use::Sends { .. },
                        ..
                    }
                )
            };
            programs.iter().any(is_told)
        }
        _ => false,
    };
    for command in [
        "git push",
        "git push origin main",
        "git push origin main 2>&1 | tail -5",
    ] {
        assert!(push(command), "{command}");
    }
    for command in [
        "git push sub main",
        "git push deep main",
        "git push dangling main",
        "mkdir origin && git push origin main",
        "cp -R sub origin; git push",
        "./tool.sh; git push origin main",
        "echo x > a; git push origin main",
        "git push origin main | mkdir origin",
        "git push origin main | ./tool.sh",
    ] {
        assert!(!push(command), "{command}");
    }
    for there in ["origin", "origin.git"] {
        let shop = Shop::new();
        std::fs::create_dir(shop.folder.join(there)).unwrap();
        for command in ["git push", "git push origin main"] {
            let named = vec![Program::Named("git".into())];
            let does = shop.does(command);
            assert!(matches!(does, Does::Partly { programs, .. } if programs == named));
        }
    }
}

/// Whatever stands beside it: what changes something never runs unasked.
#[test]
fn a_part_that_changes_something_is_never_only_a_look() {
    let shop = Shop::new();
    let files = [".", "..", "./", "''", "*", "a", "sub", "ideas.txt"];
    let writers = [
        "rm -rf",
        "rm",
        "cp ideas.txt",
        "cp sub/ideas.txt",
        "cp -R sub",
        "mv ideas.txt",
        "mv",
        "mkdir",
        "mkdir -p",
        "touch",
        "echo x >",
        "echo x >>",
        "foo",
        "./tool.sh",
        "git push",
    ];
    let readers = [
        "cat",
        "ls",
        "head",
        "wc -l",
        "grep x",
        "grep -r x",
        "cmp ideas.txt",
        "du",
        "test -e",
        "echo",
    ];
    let commands = |programs: &[&str]| -> Vec<String> {
        let each = |program| files.iter().map(move |file| format!("{program} {file}"));
        programs.iter().flat_map(each).collect()
    };
    let (writers, readers) = (commands(&writers), commands(&readers));
    for writer in &writers {
        assert_ne!(shop.does(writer), Does::OnlyLooks, "{writer}");
        for reader in readers
            .iter()
            .map(String::as_str)
            .chain(["ls", "cat", "pwd"])
        {
            for by in [" | ", "; ", " && ", " || ", " & "] {
                for command in [
                    format!("{writer}{by}{reader}"),
                    format!("{reader}{by}{writer}"),
                ] {
                    assert_ne!(shop.does(&command), Does::OnlyLooks, "{command}");
                }
            }
        }
        for other in &writers {
            let command = format!("{writer} | {other}");
            assert_ne!(shop.does(&command), Does::OnlyLooks, "{command}");
        }
    }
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

/// Any other script can write files and start programs, so there it's one that we don't know.
#[test]
fn one_replacement_by_sed_is_told_and_no_other() {
    let shop = Shop::new();
    let sed = |rest: &str| match cfg!(target_os = "macos") {
        true => format!("sed -i '' {rest}"),
        false => format!("sed -i {rest}"),
    };
    let changes = |files: &[&str]| Does::Changes {
        changes: files.iter().map(|file| (*file).to_owned()).collect(),
        deletes: vec![],
    };
    for (rest, files) in [
        (
            "'s/less > FREE_FROM/less >= FREE_FROM/' ideas.txt",
            &["ideas.txt"][..],
        ),
        (
            "'s/a\\/b/c/g' ideas.txt index.html",
            &["ideas.txt", "index.html"],
        ),
        ("'s/a/w e/2' ideas.txt", &["ideas.txt"]),
    ] {
        assert_eq!(shop.does(&sed(rest)), changes(files), "{rest}");
    }
    let unknown = Does::Partly {
        changes: vec![],
        deletes: vec![],
        programs: vec![Program::Named("sed".into())],
        unclear: vec![],
    };
    for rest in [
        "'s/a/id/e' ideas.txt",
        "'s/a/b/w out.txt' ideas.txt",
        "'s/a/b/gw out.txt' ideas.txt",
        "'s/a/b/;w out.txt' ideas.txt",
        "'s/a/b/;e id' ideas.txt",
        "'s/[/]a/b/' ideas.txt",
        "'s/a/b' ideas.txt",
        "'s/a/b/\\e' ideas.txt",
        "'s|a|b|' ideas.txt",
        "'1e id' ideas.txt",
        "'w out.txt' ideas.txt",
        "-e 's/a/b/' ideas.txt",
        "-f ideas.txt index.html",
        "'s/a/b/\nw out.txt' ideas.txt",
        "'s/a/b\\\nw x/' ideas.txt",
    ] {
        assert_eq!(shop.does(&sed(rest)), unknown, "{rest}");
    }
    for command in [
        "sed 's/a/b/' ideas.txt",
        "sed -n 1,5p ideas.txt",
        "sed -i.bak 's/a/b/' ideas.txt",
    ] {
        assert_eq!(shop.does(command), unknown, "{command}");
    }
    // Files elsewhere, or none.
    for rest in [
        "'s/a/b/' ../secret.txt",
        "'s/a/b/' out",
        "'s/a/b/'",
        "'s/a/b/' ideas.txt -n",
    ] {
        assert_eq!(shop.does(&sed(rest)), Does::Unclear, "{rest}");
    }
}
