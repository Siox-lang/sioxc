"""The comparison with VHDL twins must see each kind of difference."""

from pathlib import Path
import runpy
import tempfile
import unittest


tool = runpy.run_path(str(Path(__file__).with_name("compare-vhdl.py")))

SIOX = """$timescale 1fs $end
$scope module T $end
$scope module d $end
$var wire 4 v0 q $end
$var string 1 v1 state $end
$var wire 1 v2 bus $end
$upscope $end
$upscope $end
$enddefinitions $end
#0
$dumpvars
bxxxx v0
sAnd v1
zv2
$end
#5
b0011 v0
1v2
"""

VHDL = """$timescale
 1fs
$end
$scope vhdl_architecture t $end
$var logic 4 ! q[3:0] $end
$scope vhdl_architecture d $end
$var logic 4 ! q[3:0] $end
$var string 0 " state $end
$var logic 1 # \\bus\\ $end
$upscope $end
$upscope $end
$enddefinitions $end
$dumpvars
bUUUU !
sop_and "
Z#
$end
#0
#5
b1111 !
b11 !
H#
#9
"""


class Comparison(unittest.TestCase):
    def wave(self, text):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "wave.vcd"
            path.write_text(text)
            return tool["waveform"](path, "T")

    def differences(self, siox=SIOX, vhdl=VHDL, **options):
        return tool["compare"](self.wave(siox), self.wave(vhdl), **options)

    def test_the_same_waveform_in_both_spellings(self):
        self.assertEqual(self.differences(), [])

    def test_a_record_keeps_the_waveform(self):
        waves = {"T": self.wave(VHDL)}
        self.assertEqual(tool["recorded"](tool["record"](waves)), waves)

    def test_a_different_value(self):
        self.assertEqual(
            self.differences(siox=SIOX.replace("b0011", "b0111")),
            ["t.d.q: Siox 0111 at 5 fs, VHDL 0011 at 5 fs"],
        )

    def test_a_value_known_too_early(self):
        self.assertEqual(
            self.differences(siox=SIOX.replace("bxxxx", "b0000")),
            ["t.d.q: Siox 0000 at 0 fs, VHDL xxxx at 0 fs"],
        )

    def test_a_missing_change(self):
        self.assertEqual(
            self.differences(siox=SIOX.replace("1v2\n", "")),
            ["t.d.bus: Siox no change, VHDL 1 at 5 fs"],
        )

    def test_a_change_after_the_end(self):
        self.assertEqual(
            self.differences(siox=SIOX + "#12\n0v2\n"),
            ["Siox goes on to 12 fs, VHDL ends at 9 fs", "t.d.bus: Siox 0 at 12 fs, VHDL no change"],
        )

    def test_a_signal_on_one_side_only(self):
        vhdl = VHDL.replace("state $end", "other $end")
        self.assertEqual(
            self.differences(vhdl=vhdl),
            ["t.d.state: not in the VHDL twin", "t.d.other: not in Siox"],
        )
        self.assertEqual(self.differences(vhdl=vhdl, not_dumped=["t.d.state"]), ["t.d.other: not in Siox"])

    def test_no_signals(self):
        self.assertIn("Siox has no signals", self.differences(siox="$enddefinitions $end\n"))


if __name__ == "__main__":
    unittest.main()
