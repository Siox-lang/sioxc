"""run_parts.py DIR WHAT [+PLUSARG ...]: test `parts.siox` with cocotb through VHPI,
built in DIR. WHAT is `siox`, or `library` for the one that cocotb has for NVC, or
`nvc` for `parts.vhd` on NVC itself."""

import sys
from pathlib import Path

here = Path(__file__).resolve().parent
sys.path[:0] = [str(here), str(here.parent.parent / "scripts")]

from cocotb_siox import Siox  # noqa: E402
from cocotb_tools.runner import get_runner  # noqa: E402

directory = Path(sys.argv[1])
nvc = sys.argv[2] == "nvc"
runner = get_runner("nvc") if nvc else Siox()
if sys.argv[2] == "library":
    runner.vhpi_library = "nvc"
source = here / ("parts.vhd" if nvc else "parts.siox")
runner.build(sources=[source], hdl_toplevel="Parts", build_dir=directory)
runner.test(
    hdl_toplevel="Parts",
    hdl_toplevel_lang="vhdl",
    test_module="test_parts",
    test_dir=directory,
    waves=not nvc,
    plusargs=sys.argv[3:],
)
