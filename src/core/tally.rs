#[derive(Debug, Default, PartialEq)]
pub(super) struct Tally {
    pub passed: usize,
    pub failed: usize,
    pub errors: usize,
    pub name: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Count {
    Passed,
    Failed,
    Errors,
    Total,
}

fn count_word(word: &str) -> Option<Count> {
    Some(match word {
        "passed" | "passing" | "pass" => Count::Passed,
        "failed" | "failing" | "fail" | "failure" | "failures" => Count::Failed,
        "error" | "errors" => Count::Errors,
        "tests" | "test" | "examples" | "example" | "runs" | "run" => Count::Total,
        _ => return None,
    })
}

fn filler(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
        || matches!(
            word,
            "result" | "ok" | "ignored" | "measured" | "filtered" | "out" | "finished" | "in" | "skipped" | "skips" | "total" | "summary" | "s" | "ms" | "pending" | "todo"
                | "xfailed" | "xpassed" | "warning" | "warnings" | "deselected" | "rerun" | "executed" | "with" | "unexpected" | "ran" | "seconds" | "suites" | "after"
                | "assertions" | "slow" | "flaky" | "leaky" | "steps" | "across" | "files" | "file" | "cancelled"
        )
}

fn counts(line: &str) -> Option<Vec<(Count, usize)>> {
    let line = line.split("Duration").next().unwrap_or(line);
    let line = line.split_once("test: ").map_or(line, |(_, rest)| rest);
    let mut words: Vec<(String, &str)> = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find(|c: char| c.is_ascii_alphanumeric()) {
        let tail = &rest[start..];
        let end = tail.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(tail.len());
        let gap = &tail[end..];
        words.push((tail[..end].to_ascii_lowercase(), &gap[..gap.find(|c: char| c.is_ascii_alphanumeric()).unwrap_or(gap.len())]));
        rest = gap;
    }
    if !words.iter().all(|(word, _)| count_word(word).is_some() || filler(word)) {
        return None;
    }
    let mut found = Vec::new();
    for (n, (word, _)) in words.iter().enumerate() {
        let Some(kind) = count_word(word) else { continue };
        let before = n.checked_sub(1).map(|at| &words[at]).filter(|(_, gap)| gap.trim().is_empty()).and_then(|(word, _)| word.parse().ok());
        let after = words.get(n + 1).filter(|_| matches!(words[n].1.trim(), "" | ":" | "=")).and_then(|(word, _)| word.parse().ok());
        if let Some(count) = before.or(after) {
            found.push((kind, count));
        }
    }
    Some(found)
}

fn failed_name(line: &str) -> Option<&str> {
    let named = if let Some((name, _)) = line.strip_prefix("test ").unwrap_or(line).split_once(" ... FAILED") {
        name
    } else if let Some(rest) = line.strip_prefix("FAIL ") {
        let rest = rest.trim();
        match rest.strip_prefix('[') {
            Some(timed) => timed.split_whitespace().last()?,
            None => rest.contains(" > ").then_some(rest)?,
        }
    } else {
        ["--- FAIL: ", "FAIL: ", "FAILED ", "(fail) ", "✖ ", "✕ ", "× ", "✗ ", "✘ ", "● "].iter().find_map(|mark| line.strip_prefix(mark))?.trim()
    };
    if named.starts_with('(') || named.ends_with(':') {
        return None;
    }
    let named = named.split(" - ").next()?;
    let named = named.rsplit("::").next()?.rsplit(" › ").next()?.rsplit(" > ").next()?;
    let named = if named.ends_with([')', ']']) { named[..named.rfind(" (").max(named.rfind(" [")).unwrap_or(named.len())].trim_end() } else { named };
    (!named.is_empty()).then_some(named)
}

pub(super) fn tally(log: &str) -> Tally {
    let log = crate::compact::strip_ansi(log);
    let mut all = Tally::default();
    let (mut total, mut packages) = (0, 0);
    for line in log.lines().map(str::trim) {
        if line.starts_with("ok  \t") {
            packages += 1;
        } else if line.starts_with("--- PASS: ") {
            all.passed += 1;
        } else if line.starts_with("--- FAIL: ") {
            all.failed += 1;
        }
        if all.name.is_empty()
            && let Some(name) = failed_name(line)
        {
            all.name = name.into();
        }
        if ["Test Suites", "Test Files", "Snapshots"].iter().any(|other| line.starts_with(other)) {
            continue;
        }
        for (kind, count) in counts(line).into_iter().flatten() {
            match kind {
                Count::Passed => all.passed += count,
                Count::Failed => all.failed += count,
                Count::Errors => all.errors += count,
                Count::Total => total = total.max(count),
            }
        }
    }
    if all.passed == 0 {
        all.passed = total.saturating_sub(all.failed + all.errors).max(packages);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_counts_and_the_failing_name_are_read_from_each_runner() {
        for (log, passed, failed, name) in [
            ("running 2 tests\ntest shop::discount_applies ... FAILED\ntest shop::ok ... ok\n\ntest result: FAILED. 13 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s", 13, 1, "discount_applies"),
            ("test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\ntest result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s", 7, 0, ""),
            ("        FAIL [   0.005s] shop tests::discount\n     Summary [   0.010s] 14 tests run: 13 passed, 1 failed, 0 skipped", 13, 1, "discount"),
            ("FAILED tests/test_shop.py::test_discount - assert 1 == 2\n========= 1 failed, 13 passed, 2 warnings in 0.12s =========", 13, 1, "test_discount"),
            ("  ● shop › applies to each item\n\nTest Suites: 1 failed, 3 passed, 4 total\nTests:       1 failed, 13 passed, 14 total\nSnapshots:   0 total", 13, 1, "applies to each item"),
            (" FAIL  src/shop.test.ts > shop > applies to each item\n Test Files  1 failed | 3 passed (4)\n      Tests  1 failed | 13 passed (14)", 13, 1, "applies to each item"),
            ("✖ applies to each item (1.25ms)\nℹ tests 14\nℹ suites 0\nℹ pass 13\nℹ fail 1\nℹ cancelled 0\n✖ failing tests:", 13, 1, "applies to each item"),
            ("# tests 14\n# pass 14\n# fail 0", 14, 0, ""),
            ("  13 passing (5ms)\n  1 failing", 13, 1, ""),
            ("--- FAIL: TestDiscount (0.00s)\nFAIL\nFAIL\tshop\t0.1s\nok  \tcart\t0.2s", 1, 1, "TestDiscount"),
            ("FAIL: test_discount (shop.ShopTest)\nRan 14 tests in 0.001s\n\nFAILED (failures=1)", 13, 1, "test_discount"),
            ("(fail) shop > applies to each item [0.12ms]\n 13 pass\n 1 fail\nRan 14 tests across 1 file. [12.00ms]", 13, 1, "applies to each item"),
            ("14 examples, 1 failure", 13, 1, ""),
            ("Failed!  - Failed:     1, Passed:    13, Skipped:     0, Total:    14, Duration: 5 ms - shop.dll (net8.0)", 13, 1, ""),
            ("Tests run: 14, Failures: 1, Errors: 0, Skipped: 0", 13, 1, ""),
            ("Executed 14 tests, with 1 failure (0 unexpected) in 0.004 (0.006) seconds\nExecuted 14 tests, with 0 failures (0 unexpected) in 0.004 (0.006) seconds", 13, 1, ""),
            ("ok  | 13 passed | 0 failed (5ms)", 13, 0, ""),
            ("cargo test: 13 passed (2 suites, 0.00s)", 13, 0, ""),
        ] {
            let got = tally(log);
            assert_eq!((got.passed, got.failed, got.name.as_str()), (passed, failed, name), "{log}");
        }
        for noise in ["retry worked after 3 failed logins", "✖ 3 problems (3 errors, 0 warnings)", "Finished dev profile in 2.10s", "compiled 12 files"] {
            assert_eq!((tally(noise).passed, tally(noise).failed), (0, 0), "{noise}");
        }
    }
}
