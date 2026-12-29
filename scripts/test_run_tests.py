import pathlib, unittest
from run_tests import free_ram, passed_in_build, programs, summary

EXE = r"R:\t\debug\build\jarvis-core/7b\out\jarvis_core-7b.exe"
LOG = rf"""    Finished `test` profile [unoptimized + debuginfo] target(s) in 5.0s
     Running unittests src\lib.rs ({EXE})

running 3 tests
test lab_a ... ok
test lab_b ... late output from a thread
ok
test lab_c ... FAILED

failures:

---- lab_c stdout ----
everything looked ok

test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 1.0s

   Doc-tests jarvis_core

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
"""


class RunTests(unittest.TestCase):
    def test_only_tests_that_passed_in_the_build_are_left_out(self):
        self.assertEqual(programs(LOG), [("jarvis-core", pathlib.Path(EXE))])
        self.assertEqual(passed_in_build(LOG), {pathlib.Path(EXE): {"lab_a", "lab_b"}})

    def test_an_unfinished_build_and_a_filtered_doc_test_are_refused(self):
        self.assertRaises(SystemExit, programs, LOG.replace("Finished", "Building"))
        self.assertRaises(SystemExit, passed_in_build, LOG.replace("0 measured; 0 filtered", "0 measured; 1 filtered"))

    def test_a_part_that_died_or_lost_a_test_has_failed(self):
        good = "\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured\n"
        self.assertEqual(summary(good, ["a", "b"]), ([2, 0, 0], []))
        self.assertTrue(summary(good, ["a", "b", "c"])[1])
        self.assertTrue(summary("test a ... ", ["a"])[1])
        bad = "\nfailures:\n\n---- b stdout ----\n\nfailures:\n    b\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored;"
        self.assertEqual(summary(bad, ["a", "b"]), ([1, 1, 0], ["b"]))

    def test_free_memory_is_plausible(self):
        self.assertTrue(1 << 26 < free_ram() < 1 << 46)


if __name__ == "__main__":
    unittest.main()
