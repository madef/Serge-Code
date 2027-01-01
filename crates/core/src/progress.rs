//! Reads how far a command is while it runs: the counts the common test
//! runners print (cargo, PHPUnit, pytest, Playwright, Jest, Vitest, Go, TAP).
//! A command that prints none of them has no progress, and nothing is shown.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// Names of failed tests kept: the count itself is never cut.
const MOST_NAMES: usize = 50;

/// How far a command is, as its own output tells.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tally {
    /// Tests (or steps) finished so far.
    pub done: u64,
    /// How many there are in all, when the command said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(default)]
    pub failed: u64,
    /// The names of the failed ones, as far as the output gives them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<String>,
}

macro_rules! pattern {
    ($name:ident, $re:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($re).expect("pattern"));
    };
}

pattern!(ANSI, r"\x1b\[[0-9;?]*[A-Za-z]");
pattern!(CARGO_RUNNING, r"^running (\d+) tests?$");
pattern!(CARGO_TEST, r"^test (.+?) \.\.\. (ok|FAILED|ignored)\b");
pattern!(PHPUNIT, r"^([.FEWRSINDU]*)\s*(\d+) / (\d+) \(\s*\d+%\)$");
pattern!(PHPUNIT_FAILURE, r"^\d+\) ([\w\\]+::\S+)");
pattern!(PYTEST_COLLECTED, r"^collected (\d+) items?");
pattern!(PYTEST_LINE, r"^(\S+)\s+([.FEsxX]+)\s+\[\s*(\d+)%\]$");
pattern!(PYTEST_VERBOSE, r"^(\S+::\S+) (PASSED|FAILED|ERROR|SKIPPED|XFAIL|XPASS)\s+\[\s*(\d+)%\]$");
pattern!(PYTEST_FAILED, r"^(?:FAILED|ERROR) (\S+)");
pattern!(PLAYWRIGHT_RUNNING, r"^Running (\d+) tests? using");
pattern!(BRACKETS, r"^\[(\d+)/(\d+)\]");
pattern!(PLAYWRIGHT_LIST, r"^(✓|✔|✘|✗)\s+(\d+)\s+(.+)$");
pattern!(JEST_FILE, r"^(PASS|FAIL)\s+(\S+)");
pattern!(JEST_TESTS, r"^Tests:\s+(.+)$");
pattern!(VITEST_FILE, r"^[✓❯×]\s+(\S+)\s+\((\d+) tests?(?: \| (\d+) failed)?");
pattern!(VITEST_TESTS, r"^Tests\s+(.+)\((\d+)\)$");
pattern!(COUNT_FAILED, r"(\d+) failed");
pattern!(COUNT_TOTAL, r"(\d+) total");
pattern!(GO, r"^--- (PASS|FAIL|SKIP): (\S+)");
pattern!(TAP_PLAN, r"^1\.\.(\d+)$");
pattern!(TAP, r"^(not ok|ok) (\d+)\b\s*-?\s*(.*)$");

/// Reads the output of one command, as it comes.
#[derive(Debug, Default)]
pub struct Reader {
    /// What each stream (output, errors, and what was caught before a filter)
    /// left unfinished: a line is read whole.
    partial: [Vec<u8>; 3],
    /// How many times each line came, caught before a filter such as `tail`
    /// and on the output: what the filter lets through comes on both, in
    /// either order, and is counted once.
    came: std::collections::HashMap<String, (u32, u32)>,
    seen: bool,
    done: u64,
    total: Option<u64>,
    counted_failed: u64,
    failures: Vec<String>,
}

impl Reader {
    /// The stream of what a command wrote before one of its filters.
    pub const CAUGHT: usize = 2;

    /// Takes a piece of what the command wrote on `stream` (0, 1, or
    /// `CAUGHT`). True when the count changed.
    pub fn feed(&mut self, stream: usize, bytes: &[u8]) -> bool {
        let before = (self.seen, self.done, self.total, self.failed());
        let mut pending = std::mem::take(&mut self.partial[stream]);
        pending.extend_from_slice(bytes);
        let mut start = 0;
        // A runner that redraws its line ends it with a carriage return.
        while let Some(end) = pending[start..].iter().position(|b| *b == b'\n' || *b == b'\r') {
            let line = String::from_utf8_lossy(&pending[start..start + end]).to_string();
            let (caught, printed) = self.came.entry(line.clone()).or_default();
            let fresh = if stream == Self::CAUGHT {
                *caught += 1;
                *caught > *printed
            } else {
                *printed += 1;
                *printed > *caught
            };
            if fresh {
                self.line(&line);
            }
            start += end + 1;
        }
        // A line that never ends is not kept for ever.
        self.partial[stream] = if pending.len() - start > 64 * 1024 { Vec::new() } else { pending[start..].to_vec() };
        before != (self.seen, self.done, self.total, self.failed())
    }

    fn failed(&self) -> u64 {
        self.counted_failed.max(self.failures.len() as u64)
    }

    fn fail(&mut self, name: &str) {
        let name = name.trim();
        if !name.is_empty() && self.failures.len() < MOST_NAMES && !self.failures.iter().any(|known| known == name) {
            self.failures.push(name.to_string());
        }
    }

    fn line(&mut self, raw: &str) {
        let clean = ANSI.replace_all(raw, "");
        let line = clean.trim();
        if line.is_empty() {
            return;
        }
        let number = |text: &str| text.parse::<u64>().unwrap_or(0);
        if let Some(found) = CARGO_RUNNING.captures(line) {
            // Each test binary announces its own: they add up.
            self.total = Some(self.total.unwrap_or(0) + number(&found[1]));
        } else if let Some(found) = CARGO_TEST.captures(line) {
            self.done += 1;
            if &found[2] == "FAILED" {
                self.counted_failed += 1;
                self.fail(&found[1]);
            }
        } else if let Some(found) = PHPUNIT.captures(line) {
            self.done = number(&found[2]);
            self.total = Some(number(&found[3]));
            self.counted_failed += found[1].chars().filter(|c| matches!(c, 'F' | 'E')).count() as u64;
        } else if let Some(found) = PHPUNIT_FAILURE.captures(line) {
            self.fail(&found[1]);
        } else if let Some(found) = PYTEST_COLLECTED.captures(line) {
            self.total = Some(number(&found[1]));
        } else if let Some(found) = PYTEST_VERBOSE.captures(line) {
            self.percent(number(&found[3]));
            if matches!(&found[2], "FAILED" | "ERROR") {
                self.counted_failed += 1;
                self.fail(&found[1]);
            }
        } else if let Some(found) = PYTEST_LINE.captures(line) {
            self.percent(number(&found[3]));
            self.counted_failed += found[2].chars().filter(|c| matches!(c, 'F' | 'E')).count() as u64;
        } else if let Some(found) = PYTEST_FAILED.captures(line) {
            self.fail(&found[1]);
        } else if let Some(found) = PLAYWRIGHT_RUNNING.captures(line) {
            self.total = Some(number(&found[1]));
        } else if let Some(found) = BRACKETS.captures(line) {
            self.done = number(&found[1]);
            self.total = Some(number(&found[2]));
        } else if let Some(found) = TAP_PLAN.captures(line) {
            self.total = Some(number(&found[1]));
        } else if let Some(found) = TAP.captures(line) {
            self.done = self.done.max(number(&found[2]));
            if &found[1] == "not ok" {
                self.counted_failed += 1;
                self.fail(&found[3]);
            }
        } else if let Some(found) = PLAYWRIGHT_LIST.captures(line) {
            self.done = self.done.max(number(&found[2]));
            if matches!(&found[1], "✘" | "✗") {
                self.counted_failed += 1;
                self.fail(&found[3]);
            }
        } else if let Some(found) = VITEST_FILE.captures(line) {
            self.done += number(&found[2]);
            if let Some(failed) = found.get(3) {
                self.counted_failed += number(failed.as_str());
                self.fail(&found[1]);
            }
        } else if let Some(found) = JEST_FILE.captures(line) {
            // Jest counts files while it runs; its last lines give the tests.
            self.done += 1;
            if &found[1] == "FAIL" {
                self.counted_failed += 1;
                self.fail(&found[2]);
            }
        } else if let Some(found) = JEST_TESTS.captures(line) {
            if let Some(total) = COUNT_TOTAL.captures(&found[1]) {
                self.done = number(&total[1]);
                self.total = Some(self.done);
                self.counted_failed = COUNT_FAILED.captures(&found[1]).map(|failed| number(&failed[1])).unwrap_or(0);
            }
        } else if let Some(found) = VITEST_TESTS.captures(line) {
            self.done = number(&found[2]);
            self.total = Some(self.done);
            self.counted_failed = COUNT_FAILED.captures(&found[1]).map(|failed| number(&failed[1])).unwrap_or(0);
        } else if let Some(found) = GO.captures(line) {
            self.done += 1;
            if &found[1] == "FAIL" {
                self.counted_failed += 1;
                self.fail(&found[2]);
            }
        } else {
            return;
        }
        self.seen = true;
    }

    /// pytest says how far it is in hundredths of what it collected.
    fn percent(&mut self, percent: u64) {
        if let Some(total) = self.total {
            self.done = (total * percent.min(100) + 50) / 100;
        }
    }

    /// The count so far; none when the output never showed one.
    pub fn tally(&self) -> Option<Tally> {
        // "running 0 tests" and nothing else is not a count worth showing.
        (self.seen && (self.done > 0 || self.total.is_some_and(|total| total > 0))).then(|| Tally { done: self.total.map_or(self.done, |total| self.done.min(total)), total: self.total, failed: self.failed(), failures: self.failures.clone() })
    }
}

/// "42 / 300 · 1 failed", for a line on a screen or a summary.
pub fn brief(tally: &Tally) -> String {
    let mut text = match tally.total {
        Some(total) => format!("{} / {total}", tally.done),
        None => tally.done.to_string(),
    };
    if tally.failed > 0 {
        text.push_str(&format!(" · {} failed", tally.failed));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(output: &str) -> Option<Tally> {
        let mut reader = Reader::default();
        reader.feed(0, output.as_bytes());
        reader.tally()
    }

    #[test]
    fn cargo_adds_up_its_test_binaries() {
        let tally = read("running 2 tests\ntest a::one ... ok\ntest a::two ... FAILED\n\nrunning 1 test\ntest b ... ok\n").unwrap();
        assert_eq!((tally.done, tally.total, tally.failed), (3, Some(3), 1));
        assert_eq!(tally.failures, vec!["a::two"]);
    }

    #[test]
    fn phpunit_tells_where_it_is_on_each_line() {
        let tally = read("PHPUnit 11\n\n...............F...............................................  63 / 300 ( 21%)\n").unwrap();
        assert_eq!((tally.done, tally.total, tally.failed), (63, Some(300), 1));
        let tally = read("..E  3 / 3 (100%)\n\n1) App\\Tests\\CartTest::testTotal\nFailed asserting\n").unwrap();
        assert_eq!(tally.failures, vec!["App\\Tests\\CartTest::testTotal"]);
    }

    #[test]
    fn pytest_counts_from_what_it_collected() {
        let tally = read("collected 200 items\n\ntests/test_a.py ....F.....   [ 5%]\ntests/test_b.py ..........   [ 10%]\nFAILED tests/test_a.py::test_x - assert 1 == 2\n").unwrap();
        assert_eq!((tally.done, tally.total, tally.failed), (20, Some(200), 1));
        assert_eq!(tally.failures, vec!["tests/test_a.py::test_x"]);
    }

    #[test]
    fn playwright_and_tap_give_a_number_per_test() {
        let tally = read("Running 300 tests using 4 workers\n\n  ✓  1 [chromium] › a.spec.ts:3:1 › opens (1.2s)\n  ✘  2 [chromium] › a.spec.ts:9:1 › pays (2.0s)\n").unwrap();
        assert_eq!((tally.done, tally.total, tally.failed), (2, Some(300), 1));
        let tally = read("1..4\nok 1 - first\nnot ok 2 - second\n").unwrap();
        assert_eq!((tally.done, tally.total, tally.failed), (2, Some(4), 1));
        assert_eq!(tally.failures, vec!["second"]);
    }

    #[test]
    fn a_runner_without_a_total_still_counts() {
        let tally = read("=== RUN   TestA\n--- PASS: TestA (0.00s)\n--- FAIL: TestB (0.00s)\nok  \texample.com/pkg\t0.01s\n").unwrap();
        assert_eq!((tally.done, tally.total, tally.failed), (2, None, 1));
        assert_eq!(brief(&tally), "2 · 1 failed");
    }

    #[test]
    fn jest_ends_on_the_count_of_tests() {
        let tally = read("PASS src/a.test.js\nFAIL src/b.test.js\n\nTests:       2 failed, 298 passed, 300 total\n").unwrap();
        assert_eq!((tally.done, tally.total, tally.failed), (300, Some(300), 2));
    }

    #[test]
    fn a_line_cut_in_two_pieces_and_colours_are_read_whole() {
        let mut reader = Reader::default();
        assert!(!reader.feed(0, b"\x1b[32mrunning 5 te"));
        assert!(reader.feed(0, b"sts\x1b[0m\ntest a ... ok\n"));
        assert!(reader.feed(1, b"[3/9] Compiling\r"));
        assert_eq!(reader.tally().unwrap().total, Some(9));
    }

    #[test]
    fn what_a_filter_lets_through_is_not_counted_a_second_time() {
        let mut reader = Reader::default();
        // Caught before `| tail -3`: every line, as the tests run.
        assert!(reader.feed(Reader::CAUGHT, b"running 4 tests\ntest a ... ok\ntest b ... ok\n"));
        assert_eq!(reader.tally().unwrap().done, 2);
        reader.feed(Reader::CAUGHT, b"test c ... FAILED\n");
        // Then what tail printed; a line may even be printed before it is read as caught.
        reader.feed(0, b"test b ... ok\ntest c ... FAILED\ntest d ... ok\n");
        reader.feed(Reader::CAUGHT, b"test d ... ok\n");
        let tally = reader.tally().unwrap();
        assert_eq!((tally.done, tally.total, tally.failed), (4, Some(4), 1));
    }

    #[test]
    fn a_command_that_counts_nothing_has_no_progress() {
        assert_eq!(read("Compiling serge v1\nFinished in 3 s\nok\n"), None);
        assert_eq!(read("running 0 tests\n\ntest result: ok. 0 passed\n"), None);
    }
}
