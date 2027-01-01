"""run_counter.py DIR [+fail]: test `counter.siox` with cocotb, built in DIR."""

import sys
from pathlib import Path

here = Path(__file__).resolve().parent
sys.path[:0] = [str(here), str(here.parent.parent / "scripts")]

from cocotb_siox import Siox  # noqa: E402

directory = Path(sys.argv[1])
runner = Siox()
runner.build(
    sources=[here / "counter.siox"],
    hdl_toplevel="Counter",
    parameters={"W": 8},
    build_dir=directory,
)
runner.test(
    hdl_toplevel="Counter",
    test_module="test_counter",
    test_dir=directory,
    waves=True,
    plusargs=sys.argv[2:],
)
