"""A cocotb test of `parts.siox`, started by `run_parts.py`."""

import cocotb
from cocotb.handle import Force, Release
from cocotb.triggers import ReadOnly, ReadWrite, RisingEdge, Timer, ValueChange
from cocotb.types import Logic, LogicArray


async def edge(dut):
    dut.clk.value = 0
    await Timer(5, "ns")
    dut.clk.value = 1
    await Timer(5, "ns")


@cocotb.test()
async def finds_every_part(dut):
    names = {handle._name for handle in dut}
    assert {"clk", "link", "memory", "links", "stage", "copy_0", "copy_1", "mode"} <= names, names
    assert {handle._name for handle in dut.stage} == {"clk", "d", "q", "held"}
    assert dut.stage._def_name == "Stage"
    assert len(dut.memory) == 4 and len(dut.memory[2]) == 4
    assert dut.up.range.left == 0 and dut.link.data.range.left == 3
    assert not hasattr(dut, "nothing")


@cocotb.test()
async def writes_every_type(dut):
    dut.link.valid.value = 1
    dut.link.data.value = 9
    dut.address.value = 2
    dut.digit.value = 7
    dut.count.value = -77
    dut.level.value = -2.5
    dut.enabled.value = 1
    dut.one.value = 1
    dut.mode.value = 2
    dut.up.value = LogicArray("UW-L")
    await edge(dut)
    assert dut.out_link.valid.value == 1 and dut.out_link.data.value == 9
    assert dut.links[1].data.value == 9 and dut.memory[2].value == 9
    assert dut.memory[1].value == LogicArray("UUUU")
    assert dut.digit.value == 7 and dut.count.value == -77 and dut.level.value == -2.5
    assert dut.enabled.value == 1 and dut.one.value == 1
    assert dut.shown.value == 2
    # All nine values, where Verilog has four.
    assert str(dut.up.value) == "UW-L" and dut.up[0].value == Logic("U")


@cocotb.test()
async def runs_in_delta_cycles(dut):
    dut.link.data.value = 1
    await edge(dut)
    dut.clk.value = 0
    await Timer(5, "ns")
    dut.clk.value = 1
    await RisingEdge(dut.clk)
    # As a process that the edge wakes: the register has not changed, and what is
    # assigned now is not what it reads.
    assert dut.out_link.data.value == 1
    dut.link.data.value = 6
    await ValueChange(dut.link.data)
    await ReadWrite()
    assert dut.out_link.data.value == 1 and dut.link.data.value == 6
    await ReadOnly()
    await Timer(5, "ns")
    await edge(dut)
    assert dut.out_link.data.value == 6


@cocotb.test()
async def forces(dut):
    dut.stage.held.data.value = Force(12)
    await edge(dut)
    assert dut.out_link.data.value == 12
    dut.stage.held.data.value = Release()
    await edge(dut)
    assert dut.out_link.data.value == 6


@cocotb.test()
async def tells_names_by_their_case(dut):
    if "case" in cocotb.plusargs:
        dut.pin.value = 1
        dut.PIN.value = 0
        await Timer(1, "ns")
        assert dut.pin.value == 1 and dut.PIN.value == 0


@cocotb.test()
async def ends_at_a_write_that_cannot_be_done(dut):
    await Timer(1, "ns")
    if "range" in cocotb.plusargs:
        dut.digit.value = 12
        await Timer(1, "ns")
        print("not reached")
