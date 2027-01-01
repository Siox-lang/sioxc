"""Run cocotb tests on a Siox design, as `cocotb_tools.runner` does for others.

    from cocotb_siox import Siox
    runner = Siox()
    runner.build(sources=["counter.siox"], hdl_toplevel="Counter")
    runner.test(hdl_toplevel="Counter", test_module="test_counter")

The last source is the file with the entity; more options of the compiler, such
as `--module NAME=PATH`, go in `build_args`. The compiler is the one that SIOXC
names, or `sioxc` on PATH, and its standard library the one of SIOX_STD.

The test sees the design as one of Verilog, through VPI, or with
`runner.test(..., hdl_toplevel_lang="vhdl")` as one of VHDL, through VHPI: with
its delta cycles, all nine values of Logic, and structs and enums.

cocotb 2.1's libraries for Icarus Verilog and for Active-HDL are what the design
loads: the libraries differ in what they work around, and these work around
nothing here. The one for NVC works too (`vhpi_library = "nvc"`), but it asks for a
name in capitals, so it finds neither of two that differ only in that.
"""

import os
import shutil
from pathlib import Path

import cocotb_tools.config
from cocotb_tools.runner import Runner, Verilog


class Siox(Runner):
    # The simulator whose library of cocotb is loaded.
    vpi_library = "icarus"
    vhpi_library = "activehdl"
    supported_gpi_interfaces = {"verilog": ["vpi"], "vhdl": ["vhpi"]}

    def _simulator_in_path(self):
        self.compiler = os.environ.get("SIOXC") or shutil.which("sioxc")
        if self.compiler is None:
            raise SystemExit("ERROR: sioxc not found: put it on PATH, or name it in SIOXC")

    def _check_hdl_toplevel_lang(self, hdl_toplevel_lang):
        # What cocotb asks is which interface to use.
        return super()._check_hdl_toplevel_lang(hdl_toplevel_lang or "verilog")

    def test(self, *arguments, hdl_toplevel_lang=None, gpi_interfaces=None, **options):
        # One interface: cocotb asks for all that a simulator has.
        lang = self._check_hdl_toplevel_lang(hdl_toplevel_lang)
        return super().test(
            *arguments,
            hdl_toplevel_lang=lang,
            gpi_interfaces=gpi_interfaces or self.supported_gpi_interfaces[lang],
            **options,
        )

    def build(self, *, sources=(), **options):
        # cocotb knows a language by the end of a file's name, and not this one.
        super().build(sources=[Verilog(source) for source in sources], **options)

    def _get_include_options(self, includes):
        if includes:
            raise ValueError("Siox has no include directories; use --module in build_args")
        return []

    def _get_define_options(self, defines):
        return [
            word
            for name, value in defines.items()
            for word in ("--cfg", f'{name}="{value}"' if value not in (None, "") else name)
        ]

    def _get_parameter_options(self, parameters):
        return []  # They are part of --top.

    @property
    def sim_file(self) -> Path:
        return self.build_dir / f"{self.hdl_toplevel or self.sim_hdl_toplevel}.sim"

    def _build_command(self):
        if self.hdl_toplevel is None:
            raise ValueError("hdl_toplevel is required for a Siox build")
        *_, source = [source.value for source in self._sources]
        top = self.hdl_toplevel
        if self.parameters:
            top += f"<{', '.join(f'{name} = {value}' for name, value in self.parameters.items())}>"
        standard = os.environ.get("SIOX_STD")
        return [
            [self.compiler, str(source), "--emit", "sim", "--top", top]
            + (["--std", standard] if standard else [])
            + self._get_define_options(self.defines)
            + self._get_include_options(self.includes)
            + self._get_parameter_options(self.parameters)
            + [str(argument.value) for argument in self._build_args]
            + ["-o", str(self.sim_file)]
        ]

    def _waves_file(self):
        return f"{self.sim_hdl_toplevel}.fst"

    def _test_command(self):
        if self.pre_cmd is not None:
            raise RuntimeError("pre_cmd is not implemented for Siox.")
        interface = self.gpi_interfaces[0]
        simulator = {"vpi": self.vpi_library, "vhpi": self.vhpi_library}[interface]
        library = cocotb_tools.config.lib_name_path(interface, simulator)
        if interface == "vhpi":
            # A write is what a process assigns, so cocotb need not hold it back.
            self.env["COCOTB_TRUST_INERTIAL_WRITES"] = "1"
        return [
            [
                *self._get_sim_cmd_prefix(),
                str(self.sim_file),
                f"--{interface}",
                str(library),
                *(["-o", self._waves_file()] if self.waves or self.gui else []),
                *self.test_args,
                *self.plusargs,
                *self._get_sim_cmd_suffix(),
            ]
        ]
