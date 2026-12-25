//! `hawk completions powershell`: a script that completes commands and options with Tab. It is
//! made from the table of [`help`], so it knows what this version of `hawk` knows.

use std::fmt::{self, Write};

use crate::help::{self, COMMANDS, Entry};

/// The script before and after the generated tables. It returns nothing where a path may
/// follow; PowerShell then completes file names itself.
const HEAD: &str = "\
# Tab completion of hawk for Windows PowerShell 5.1 and PowerShell 7.
# Made by: hawk completions powershell
Register-ArgumentCompleter -Native -CommandName hawk, hawk.exe -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
";
const TAIL: &str = r"
    $word = [string]$wordToComplete
    # What is typed between the program name and the word at the cursor.
    $typed = @($commandAst.CommandElements | Select-Object -Skip 1 |
        Where-Object { $_.Extent.EndOffset -lt $cursorPosition } |
        ForEach-Object { $_.Extent.Text })

    $before = $typed -join ' '
    $found = $null
    if ($words.Contains($before)) {
        $found = $words[$before]
    } elseif ($typed.Count -gt 0) {
        $name = $typed[0]
        $skip = 1
        if ($typed.Count -gt 1 -and $words.Contains($name)) {
            $name = $typed[0] + ' ' + $typed[1]
            $skip = 2
        }
        if (-not $commands.Contains($name)) { return }
        $command = $commands[$name]
        $arguments = 0
        $value = $false
        foreach ($text in @($typed | Select-Object -Skip $skip)) {
            if ($value) { $value = $false }
            elseif ($command.WithValue -contains $text) { $value = $true }
            elseif (-not $text.StartsWith('--')) { $arguments++ }
        }
        # The value of an option, or an argument such as a path, is expected.
        if ($value) { return }
        if ($arguments -lt $command.Arguments -and -not $word.StartsWith('-')) { return }
        $found = $command.Options
    }
    if ($null -eq $found) { return }
    foreach ($text in $found.Keys) {
        $fits = $text.StartsWith($word, [StringComparison]::OrdinalIgnoreCase)
        if ($fits -and $typed -notcontains $text) {
            [System.Management.Automation.CompletionResult]::new(
                $text, $text, 'ParameterValue', $found[$text])
        }
    }
}
";

/// The script for PowerShell.
pub fn powershell() -> String {
    let mut out = HEAD.to_string();
    // Writing to a string cannot fail.
    let _ = tables(&mut out);
    out.push_str(TAIL);
    out
}

/// `$words`: what may follow certain words, with explanations. `$commands`: for each command
/// the number of its arguments, its options with explanations, and those that take a value.
fn tables(out: &mut impl Write) -> fmt::Result {
    let first = help::first_words(|_| true);
    let commands: Vec<_> = first.iter().map(|word| (*word, summary(word))).collect();
    writeln!(out, "    $words = @{{")?;
    words(out, "", &commands)?;
    words(out, "help", &commands)?;
    words(
        out,
        "completions",
        &[("powershell", "PowerShell 5.1 or 7".to_string())],
    )?;
    for group in first {
        let entries = COMMANDS.iter().filter(|entry| entry.first_word() == group);
        let second: Vec<_> = entries
            .filter_map(|entry| Some((entry.second_word()?, entry.summary.to_string())))
            .collect();
        if !second.is_empty() {
            words(out, group, &second)?;
        }
    }
    writeln!(out, "    }}\n    $commands = @{{")?;
    for entry in COMMANDS {
        command(out, entry)?;
    }
    writeln!(out, "    }}")
}

/// The summary of a command, or what a group contains.
fn summary(word: &str) -> String {
    let entry = COMMANDS.iter().find(|entry| entry.name == word);
    entry.map_or_else(
        || help::second_words(word).join(", "),
        |entry| entry.summary.to_string(),
    )
}

fn words(out: &mut impl Write, after: &str, words: &[(&str, String)]) -> fmt::Result {
    writeln!(out, "        {} = [ordered]@{{", quote(after))?;
    for (word, text) in words {
        writeln!(out, "            {} = {}", quote(word), quote(text))?;
    }
    writeln!(out, "        }}")
}

fn command(out: &mut impl Write, entry: &Entry) -> fmt::Result {
    let with_value = entry.options.iter().filter(|o| !o.value.is_empty());
    let values: Vec<_> = with_value.map(|option| quote(option.name)).collect();
    writeln!(out, "        {} = @{{", quote(entry.name))?;
    writeln!(out, "            Arguments = {}", arguments(entry))?;
    writeln!(out, "            WithValue = @({})", values.join(", "))?;
    writeln!(out, "            Options = [ordered]@{{")?;
    for option in entry.options {
        let (name, text) = (quote(option.name), quote(option.text));
        writeln!(out, "                {name} = {text}")?;
    }
    writeln!(out, "                '--help' = 'Explain this command'")?;
    writeln!(out, "            }}\n        }}")
}

/// How many arguments the command requires before its options.
fn arguments(entry: &Entry) -> usize {
    let syntax = entry.syntax.first().copied().unwrap_or("");
    let words = syntax.split_whitespace();
    words.take_while(|word| word.starts_with('<')).count()
}

/// A string literal of PowerShell in which nothing is replaced.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_text_and_counts_arguments() {
        assert_eq!(quote("it's $x"), "'it''s $x'");
        let count = |name: &str| {
            let entry = COMMANDS.iter().find(|entry| entry.name == name);
            arguments(entry.expect("in the table"))
        };
        assert_eq!(count("drives"), 0);
        assert_eq!(count("export"), 1);
        assert_eq!(count("find"), 2);
        assert_eq!(count("bench treemap"), 0);
    }

    #[test]
    fn the_script_knows_every_command_and_option() {
        let script = powershell();
        // Windows PowerShell decodes the output of programs with the code page of the console.
        assert!(script.is_ascii());
        for entry in COMMANDS {
            let start = format!("\n        {} = @{{\n", quote(entry.name));
            let (_, after) = script.split_once(&start).expect("command");
            let (block, _) = after.split_once("\n        }\n").expect("end");
            for option in entry.options {
                assert!(block.contains(&format!("{} = '", quote(option.name))));
            }
            assert!(script.contains(&format!("            {} = '", quote(entry.first_word()))));
        }
    }

    /// Without PowerShell at hand this at least finds a bracket that is not closed.
    #[test]
    fn the_brackets_of_the_script_match() {
        let mut open = Vec::new();
        for line in powershell().lines() {
            if line.trim_start().starts_with('#') {
                continue;
            }
            for (number, part) in line.split('\'').enumerate() {
                // Every second part is in quotes. A doubled quote adds an empty part.
                for c in part.chars().filter(|_| number % 2 == 0) {
                    match c {
                        '(' => open.push(')'),
                        '[' => open.push(']'),
                        '{' => open.push('}'),
                        ')' | ']' | '}' => assert_eq!(open.pop(), Some(c), "{line}"),
                        _ => {}
                    }
                }
            }
        }
        assert!(open.is_empty());
    }
}
