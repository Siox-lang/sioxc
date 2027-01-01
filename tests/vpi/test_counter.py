"""A cocotb test of `counter.siox`, started by `run_counter.py`."""

import cocotb
from cocotb.clock import Clock
from cocotb.handle import Force, Release
from cocotb.triggers import (
    ClockCycles, FallingEdge, NextTimeStep, ReadOnly, ReadWrite, RisingEdge, Timer,
)
from cocotb.utils import get_sim_time


async def reset(dut):
    cocotb.start_soon(Clock(dut.clk, 10, "ns").start())
    dut.rst.value = 1
    dut.step.value = 1
    await ClockCycles(dut.clk, 2)
    await FallingEdge(dut.clk)
    dut.rst.value = 0


@cocotb.test()
async def counts(dut):
    await reset(dut)
    assert len(dut.count) == 8  # The parameter that `run_counter.py` gives.
    assert dut.count.value == 0
    await ClockCycles(dut.clk, 5)
    # The register has not changed at the edge itself.
    assert dut.count.value == 4
    await ReadWrite()
    assert dut.count.value == 5
    await ReadOnly()
    assert dut.held.value == 5
    now = get_sim_time("ps")
    await NextTimeStep()
    assert get_sim_time("ps") > now


@cocotb.test()
async def has_unknown_values(dut):
    dut.step.value = cocotb.types.LogicArray("01XZ")
    await Timer(1, "ns")
    assert str(dut.step.value) == "01XZ"


@cocotb.test()
async def forces(dut):
    await reset(dut)
    dut.held.value = Force(200)
    await ClockCycles(dut.clk, 3)
    assert dut.count.value == 200
    dut.held.value = Release()
    await RisingEdge(dut.clk)
    await FallingEdge(dut.clk)
    assert dut.count.value != 200


@cocotb.test()
async def fails_when_asked(dut):
    await Timer(1, "ns")
    if "range" in cocotb.plusargs:
        dut.digit.value = 12
        await Timer(1, "ns")
        print("not reached")
    assert "fail" not in cocotb.plusargs
