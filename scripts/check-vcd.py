#!/usr/bin/env python3
"""Small semantic checker for VCDs emitted by native corpus executables."""

from __future__ import annotations

import argparse
from pathlib import Path


def read_vcd(
    path: Path, declarations: dict[str, tuple[str, int]] | None = None,
) -> tuple[dict[str, list[tuple[int, str]]], list[int]]:
    text = path.read_text()
    for required in ("$timescale 1fs $end", "$enddefinitions $end"):
        if required not in text:
            raise AssertionError(f"{path}: missing {required}")

    scopes: list[str] = []
    # Names of one signal share its identifier.
    identifiers: dict[str, list[str]] = {}
    wire_widths: dict[str, int] = {}
    changes: dict[str, list[tuple[int, str]]] = {}
    timestamps: list[int] = []
    now = 0
    for line in text.splitlines():
        if line.startswith("$scope "):
            scopes.append(line.split()[2])
        elif line.startswith("$upscope"):
            scopes.pop()
        elif line.startswith("$var "):
            fields = line.split()
            name = ".".join([*scopes, fields[4]])
            identifiers.setdefault(fields[3], []).append(name)
            if declarations is not None:
                declarations[name] = (fields[1], int(fields[2]))
            if fields[1] == "wire":
                wire_widths[fields[3]] = int(fields[2])
        elif line.startswith("#"):
            now = int(line[1:])
            timestamps.append(now)
        elif line and line[0] in "01xzXZ":
            identifier = line[1:]
            for name in identifiers.get(identifier, []):
                changes.setdefault(name, []).append((now, line[0].lower()))
        elif line and line[0] in "bBrRsS":
            value, identifier = line[1:].split(maxsplit=1)
            if line[0] in "bB" and identifier in wire_widths:
                if len(value) > wire_widths[identifier]:
                    raise AssertionError(
                        f"{identifiers[identifier][0]}: {len(value)} waveform bits "
                        f"exceed the declared width {wire_widths[identifier]}"
                    )
            for name in identifiers.get(identifier, []):
                changes.setdefault(name, []).append((now, value.lower()))

    if timestamps != sorted(timestamps):
        raise AssertionError(f"{path}: timestamps are not monotonic")
    return changes, timestamps


def values(changes: dict[str, list[tuple[int, str]]], path: str) -> list[str]:
    try:
        return [value for _, value in changes[path]]
    except KeyError as error:
        raise AssertionError(f"missing VCD signal {path}") from error


def check_profile(
    profile: str, changes: dict[str, list[tuple[int, str]]],
    declarations: dict[str, tuple[str, int]] | None = None,
) -> None:
    if profile == "aggregate_constant_contexts_test":
        assert declarations is not None, "aggregate constants require VCD declaration metadata"
        root = "AggregateConstantContexts.dut."
        expected = {
            name: (3, [(0, "101"), (1_000_000, "011")])
            for name in ("source", "result")
        }
        expected.update({
            f"lanes[{index}]": (64, [(0, f"{value:064b}")])
            for index, value in enumerate((10, 11))
        })
        for name, (width, events) in expected.items():
            path = root + name
            assert declarations.get(path) == ("wire", width), path
            assert changes.get(path) == events, path
    elif profile == "packed_logic_index_test":
        root = "PackedLogicIndexTest.probe."
        expected = {
            "index": [(time * 1_000_000, f"{value:064b}")
                      for time, value in enumerate((6, 5, 4, 3, 0, 8, 7, 6))],
            "seen": [(0, "x"), (7_000_000, "z")],
            "nested": [(0, "x"), (7_000_000, "z")],
            "wide": [(0, "x")],
            "dynamic": [(0, "x"), (1_000_000, "z"), (2_000_000, "x"),
                        (3_000_000, "x"), (4_000_000, "x"), (5_000_000, "0"),
                        (6_000_000, "1"), (7_000_000, "z")],
            "value.data": [(0, "01xzxx01x"), (7_000_000, "01zxxx01x")],
            "value.wide": [(0, "01xzxx01x" * 9)],
        }
        for name, events in expected.items():
            assert changes.get(root + name) == events, name
    elif profile == "length_expr_test":
        assert changes["LengthExprTest.dut.source"] == [(0, "1001")]
        assert changes["LengthExprTest.dut.value"] == [(0, "001")]
    elif profile == "consteval_contexts_test":
        assert changes["ConstantContexts.dut.source"] == [(0, "low"), (1_000_000, "above")]
        assert changes["ConstantContexts.dut.constant_choice"] == [(0, f"{13:064b}")]
        assert changes["ConstantContexts.dut.runtime_choice"] == [
            (0, f"{13:064b}"), (1_000_000, f"{21:064b}")
        ]
        assert changes["ConstantContexts.dut.generated_choice"] == [(0, f"{14:064b}")]
        assert changes["ConstantContexts.dut.packed_choice"] == [(0, f"{8:08b}")]
        assert changes["ConstantContexts.dut.wrapped_choice"] == [(0, f"{144:08b}")]
    elif profile == "enum_phase_values_test":
        root = "EnumPhaseValues.dut."
        for name in ("value", "seen"):
            assert changes[root + name] == [(0, "low"), (1_000_000, "high")], name
        assert changes[root + "inherited"] == [(0, "high")]
        assert changes[root + "normalized"] == [(0, "next")]
        assert changes[root + "code"] == [(0, f"{9:064b}"), (1_000_000, f"{10:064b}")]
        assert changes[root + "macro_value"] == [(0, "next")]
        assert changes[root + "macro_code"] == [(0, f"{22:064b}")]
    elif profile == "enum_owner_alias_test":
        root = "EnumOwnerAliasTest.dut."
        assert changes[root + "zero_code"] == [(0, f"{31:064b}")]
        for name, first, second in (("left_code", 9, 17), ("right_code", 3, 5),
                                    ("matched_code", 9, 17), ("forwarded_code", 9, 17)):
            assert changes[root + name] == [(0, f"{first:064b}"),
                                            (1_000_000, f"{second:064b}")], name
    elif profile == "enum_constant_values_test":
        root = "EnumConstantValues.dut."
        for signal, expected in {
            "a": [(0, "1"), (1_000_000, "x"), (2_000_000, "z")],
            "b": [(0, "0"), (1_000_000, "1")],
            "both": [(0, "0"), (1_000_000, "x")],
            # `a` and `b` are written together, so there is no 'x' in between.
            "either": [(0, "1")],
            "inverted": [(0, "0"), (1_000_000, "x")],
            "shared": [(0, "x"), (2_000_000, "1")],
        }.items():
            assert changes[root + signal] == expected, signal
    elif profile == "generic_layout_values_test":
        assert changes["GenericLayoutValues.dut.value"] == [
            (0, "101"), (1_000_000, "011")
        ]
    elif profile == "trait_value_arguments_test":
        assert changes["TraitValueArgumentsTest.dut.result"] == [
            (0, f"{42:064b}"), (1_000_000, f"{47:064b}")
        ]
    elif profile == "range_hook_identity_test":
        root = "RangeRoles.dut."
        for signal, initial, updated in [("canonical", 15, 19), ("explicit", 107, 113)]:
            assert changes[root + signal] == [
                (0, f"{initial:064b}"), (1_000_000, f"{updated:064b}")
            ]
    elif profile == "bool_literal_identity_test":
        root = "BoolLiterals.dut."
        assert values(changes, root + "yes") == ["true"]
        assert values(changes, root + "no") == ["false"]
        assert changes[root + "enabled"] == [(0, "true"), (2_000_000, "false")]
        assert changes[root + "selected"] == [
            (0, f"{13:064b}"), (2_000_000, f"{29:064b}")
        ]
    elif profile in ("entity_aliases_test", "entity_alias_connections_test"):
        root, expected = (
            ("AliasTest", (7, 7, 7)) if profile == "entity_aliases_test"
            else ("AliasOrder", (17, 17, 17))
        )
        for instance, value in zip(("direct", "group[0]", "group[1]"), expected):
            path = f"{root}.{instance}.value"
            assert values(changes, path)[-1] == f"{value:064b}", path
    elif profile == "generic_entity_aliases_test":
        root = "GenericAliases."
        for instance, value in (("direct", 9), ("group[0]", 10), ("group[1]", 10), ("selected", 11)):
            path = root + instance + ".count"
            assert values(changes, path)[-1] == f"{value:064b}", path
        for instance, value in (("group[0]", 11), ("group[1]", 22), ("selected", 31)):
            path = root + instance + ".value"
            assert values(changes, path)[-1] == f"{value:064b}", path
        assert float(values(changes, root + "direct.value")[-1]) == 2.5
    elif profile == "generic_data_aliases_test":
        assert values(changes, "AliasData.wire.value")[-1] == f"{6:09b}"
        assert values(changes, "AliasData.wide.value")[-1] == f"{11:010b}"
    elif profile == "concurrent_process_test":
        for signal, when in [("a", 2_000_000), ("b", 1_000_000)]:
            expected = [(0, "0"), (when, "1")]
            assert changes[f"ConcurrentProcessTest.dut.{signal}"] == expected
            assert changes[f"ConcurrentProcessTest.dut.seen_{signal}"] == expected
    elif profile == "metavalue_state_test":
        root = "MetavalueStateTest.dut."
        assert changes[root + "comb"] == [(0, "x000"), (3_000_000, "0000")]
        # The driver under `clear` has written nothing yet: it holds 'U'.
        assert values(changes, root + "concurrent") == ["xxxx", "x000"]
        assert changes[root + "reg"] == [
            (0, "xxxx"), (1_000_000, "x000"), (4_000_000, "0000")
        ]
        assert values(changes, root + "narrowed") == ["xxxx"]
    elif profile == "packed_partial_write_test":
        root = "PackedPartialWriteTest.comb."
        assert values(changes, root + "q") == ["00001010"]
        assert values(changes, root + "neutral") == ["zzzz1z1z"]
    elif profile == "basic_mux":
        assert changes["BasicMuxTest.dut.y"] == [
            (time, f"{value:08b}") for time, value in
            [(0, 60), (1_000_000, 165), (2_000_000, 126), (4_000_000, 18)]
        ]
    elif profile == "register":
        assert changes["RegisterExampleTest.dut.q"] == [
            (time, f"{value:08b}") for time, value in
            [(0, 0), (1_000_000, 42), (3_000_000, 7), (5_000_000, 0)]
        ]
    elif profile == "fsm":
        assert changes["FsmExampleTest.dut.state"] == [
            (0, "idle"), (2_000_000, "active"), (4_000_000, "done"), (6_000_000, "idle")
        ]
        assert changes["FsmExampleTest.dut.done"] == [(0, "0"), (4_000_000, "1"), (6_000_000, "0")]
    elif profile == "enum_event_monitor":
        assert changes["EnumEventMonitorTest.dut.changes"] == [
            (0, "00000000"), (1_000_000, "00000001"), (3_000_000, "00000010")
        ]
        assert changes["EnumEventMonitorTest.dut.previous"] == [(0, "idle"), (3_000_000, "burst")]
    elif profile == "packet_struct_event":
        unset = "x" * 128
        zero = "0" * 128
        wide = "1" + "0" * 63 + "z" + "0" * 62 + "x"
        root = "PacketArrayHistoryTest.dut."
        # The harness resets design storage between the two named tests, one
        # femtosecond after the first finishes at 3 ns. The design of the
        # test that has ended is then as its signals are declared: only the
        # test that runs gives its design the values it declares.
        reset = 3_000_001
        assert changes[root + "index"] == [
            (time, f"{value:064b}") for time, value in
            [(0, 3), (2_000_000, 2), (3_000_000, 3), (reset, 0)]
        ]
        assert changes[root + "history[-1].payload.data"] == [
            (0, unset), (1_000_000, zero), (2_000_000, wide),
            (3_000_000, f"{21:0128b}"), (reset, unset)
        ]
        assert changes[root + "selected.payload.data"] == [
            (0, unset), (1_000_000, zero), (3_000_000, f"{21:0128b}"), (reset, unset)
        ]
        root = "PacketStructEventTest.dut."
        assert changes[root + "changes"] == [(0, "x" * 8)] + [
            (time, f"{value:08b}") for time, value in
            [(reset, 0), (reset + 1_000_000, 1),
             (reset + 2_000_000, 2), (reset + 4_000_000, 3)]
        ]
        # Nothing has been saved before the first event. Each field of the old
        # value is the one before its own last change: the data was 0 before it
        # became 21, and does not change again.
        assert changes[root + "previous.payload.data"] == [
            (0, unset), (reset, unset), (reset + 1_000_000, zero)
        ]
    elif profile == "stream_bus":
        root = "StreamBusExampleTest.dut."
        # The first stimulus is written at time zero.
        assert changes[root + "received"] == [(0, "10100101")]
        assert changes[root + "seen"] == [(0, "1"), (2_000_000, "0")]
        assert changes[root + "ready"] == [(0, "1"), (1_000_000, "0")]
    elif profile == "producer_consumer":
        root = "ProducerConsumerTest.dut."
        # `accept` changes half a period before a rising edge.
        times = [0, 5_000_000, 7_000_000, 9_000_000, 17_000_000, 19_000_000]
        for signal, width, numbers in [
            ("count", 8, [0, 1, 2, 3, 4, 5]),
            ("sum", 16, [0, 10, 21, 33, 46, 60]),
            ("last", 8, [0, 10, 11, 12, 13, 14]),
            ("offered", 8, [10, 11, 12, 13, 14, 15]),
        ]:
            assert changes[root + signal] == [
                (time, f"{number:0{width}b}") for time, number in zip(times, numbers)
            ], signal
        assert changes[root + "stream.ready"] == [
            (0, "0"), (4_000_000, "1"), (11_000_000, "0"), (16_000_000, "1")
        ]
    elif profile == "attribute_usage":
        root = "AttributeUsageTest.dut."
        assert changes[root + "q"] == [(0, "00011001"), (1_000_000, "00011010")]
        for signal, number in [("overridden", 7), ("inherited", 16), ("defaulted", 4)]:
            assert changes[root + signal] == [(0, f"{number:064b}")]
    elif profile == "initializer_cfg_test":
        root = "InitializerCfgTest.dut."
        initial = "1" + "0" * 63 + "z" + "0" * 62 + "x"
        changed = "1" + "0" * 63 + "1" + "0" * 62 + "x"
        # make waits 1 ns, publish's delayed write/condition waits another
        # 1 ns. No hardware/stimulus or intermediate-default samples precede
        # completion at 2 ns; the ordinary process then writes at 3 ns.
        for prefix in (root, root + "packet."):
            assert changes[prefix + "n"] == [(2_000_000, f"{14:064b}")]
            assert changes[prefix + "mark"] == [(2_000_000, "z")]
            assert changes[prefix + "data"] == [(2_000_000, initial), (3_000_000, changed)]
    elif profile == "process_value_cfg_test":
        for signal in ("pulse", "seen"):
            assert changes["ValueCfgTest.dut." + signal] == [(0, "0"), (7_000_000, "1")]
        for signal in ("flags", "echoed"):
            # Publish finishes at 8 ns; hold's inclusive 0..2 adds 3 ns.
            # Four 1-ns calls and the loop-bound call reach 16 ns, then
            # the first delay expires at 17 ns. The next assignment starts
            # at 18 ns, suspends for 1 ns, and expires 1 ns later at 20 ns.
            for index, time in [(0, 17_000_000), (1, 20_000_000)]:
                assert changes[f"ValueCfgTest.dut.{signal}[{index}]"] == [(0, "0"), (time, "1")]
    elif profile == "runtime_packed_read_test":
        expected = [
            (0, "0"), (1_000_000, "x"), (2_000_000, "1"),
            (3_000_000, "z"), (4_000_000, "0"), (5_000_000, "1"),
            (6_000_000, "0"),
        ]
        for signal in ("ascending", "descending"):
            assert changes["RuntimePackedReadTest.dut." + signal] == expected
    elif profile == "runtime_packed_write_test":
        root = "RuntimePackedWriteTest.dut."
        def frame(low: str, middle: str, high: str) -> str:
            return high + "0" * 62 + middle + "0" * 63 + low
        expected = [
            (0, "0" * 128),
            (2_000_000, frame("x", "1", "0")),
            (4_000_000, frame("x", "1", "z")),
            (6_000_000, frame("x", "0", "z")),
            (8_000_000, frame("1", "1", "z")),
        ]
        # An ascending vector's left label (-64) is its MSB (#853): it dumps
        # the same labels mirrored.
        mirrored = [(time, bits[::-1]) for time, bits in expected]
        for signal in ("descending", "d"):
            assert changes[root + signal] == expected
        for signal in ("ascending", "a"):
            assert changes[root + signal] == mirrored
    elif profile == "runtime_vector_index_test":
        root = "RuntimeVectorIndexTest."
        assert changes[root + "dut.q"] == [
            (0, "1"), (2_000_000, "x")
        ]
        assert changes[root + "wide.q"] == [
            (0, "0"), (4_000_000, "1"), (6_000_000, "x"), (8_000_000, "1")
        ]
    elif profile == "process_aggregate_metadata_test":
        root = "ProcessAggregateMetadataTest.dut."
        wide = "1" + "0" * 63 + "z" + "0" * 62 + "x"
        for port in ("data.", "echoed."):
            assert changes[root + port + "bits[-1]"] == [(0, "1xz0"), (5_000_000, "z100")]
            assert changes[root + port + "bits[0]"] == [
                (0, "0zx1"), (3_000_000, "zx01"), (4_000_000, "1111")
            ]
            assert values(changes, root + port + "wide") == [wide]
            assert values(changes, root + port + "count") == [f"{n:064b}" for n in (7, 12, 23)]
            assert values(changes, root + port + "mark") == ["z", "x"]
        assert changes[root + "flipped[3]"] == [(0, "0xx1"), (5_000_000, "x011")]
        assert changes[root + "flipped[2]"] == [
            (0, "1xx0"), (3_000_000, "xx10"), (4_000_000, "0000")
        ]
        resolved = "ProcessAggregateMetadataTest.resolved."
        assert changes[resolved + "data[0]"] == [(0, "0000"), (6_000_000, "1xz0")]
        assert changes[resolved + "result"] == [
            (0, "zzzz"), (6_000_000, "0xx1"), (7_000_000, "zzzz")
        ]
    elif profile == "aggregate_operator_values_test":
        root = "AggregateOperatorValuesTest.dut."
        assert values(changes, root + "meta[-1]") == ["1xz0"]
        assert values(changes, root + "meta[0]") == ["0zx1"]
        assert values(changes, root + "flipped[3]") == ["0xx1"]
        assert values(changes, root + "flipped[2]") == ["1xx0"]
        assert values(changes, root + "literal_meta[7]") == ["1xx0"]
        assert values(changes, root + "literal_meta[6]") == ["0xx0"]
        assert values(changes, root + "masked[4]") == [f"{1 << 127:0128b}"]
        assert values(changes, root + "masked[3]") == [f"{2:0128b}"]
        assert values(changes, root + "inverted[2]") == [f"{(1 << 127) - 1:0128b}"]
        assert values(changes, root + "inverted[1]") == ["0" * 128]
        assert values(changes, root + "selected[5]") == ["1", "x"]
        assert values(changes, root + "selected[3]") == ["0", "x"]
        assert values(changes, root + "y[11]") == ["1", "x"]
        assert values(changes, root + "joined[3].n") == [f"{7:064b}"]
        assert values(changes, root + "joined[2].n") == [f"{12:064b}"]
    elif profile == "hardware_procedure_places_test":
        root = "HardwareProcedurePlacesTest.dut."
        assert values(changes, root + "packed_meta") == ["1xz0"]
        assert values(changes, root + "packed_result") == ["00000000", "10100011"]
        assert values(changes, root + "dynamic_bit") == ["00000000", "00001000", "00011000"]
        assert values(changes, root + "signal_twice") == [f"{n:0128b}" for n in (0, 1, 2)]
        assert values(changes, root + "selected") == [f"{n:0128b}" for n in (0, 1 << 127)]
        assert values(changes, root + "untouched") == ["0" * 128]
        assert values(changes, root + "local_result") == [f"{(1 << 127) + 2:0128b}"]
        assert values(changes, root + "local_tag") == [f"{ord('λ'):032b}"]
    elif profile == "fifo_test":
        assert values(changes, "FifoTest.d.count") == [
            "000",
            "001",
            "010",
            "011",
            "010",
            "001",
            "000",
        ]
        # Nothing resets the memory: an element never written is unknown.
        assert values(changes, "FifoTest.d.dout") == [
            "xxxxxxxx",
            "00001011",
            "00010110",
            "00100001",
            "xxxxxxxx",
        ]
        assert values(changes, "FifoTest.d.empty") == ["1", "0", "1"]
    elif profile == "regfile_test":
        assert values(changes, "T.d.regs[2]") == ["xxxxxxxx", "01100011"]
        assert values(changes, "T.d.rdata") == ["xxxxxxxx", "01100011"]
    elif profile == "spi_test":
        assert values(changes, "SpiTest.d.rx")[-1] == "10100101"
        assert values(changes, "SpiTest.d.busy") == ["0", "1", "0"]
        assert values(changes, "SpiTest.d.m.bits")[-1] == "1000"
    elif profile == "stream_test":
        assert values(changes, "StreamTest.dut.got") == ["00101010"]
        assert values(changes, "StreamTest.dut.wire.valid") == ["1"]
        assert values(changes, "StreamTest.dut.wire.data") == ["00101010"]
    elif profile == "protocol_view_traits_test":
        # The first stimulus is written at time zero. The I2C target releases
        # the line and the controller pulls it low in one delta cycle, so it
        # stays low.
        assert values(changes, "ProtocolViewTraitsTest.spi.controller_rx") == [
            "00111100",
            "11100111",
        ]
        assert values(changes, "ProtocolViewTraitsTest.spi.peripheral_rx") == [
            "10100101",
            "00010010",
        ]
        assert values(changes, "ProtocolViewTraitsTest.spi.selected") == ["1", "0"]
        assert values(changes, "ProtocolViewTraitsTest.i2c.controller_sample") == [
            "1",
            "0",
        ]
        assert values(changes, "ProtocolViewTraitsTest.i2c.target_sample") == [
            "1",
            "0",
        ]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("vcd", type=Path)
    parser.add_argument("--profile")
    args = parser.parse_args()
    declarations: dict[str, tuple[str, int]] = {}
    changes, _ = read_vcd(args.vcd, declarations)
    if args.profile:
        check_profile(args.profile, changes, declarations)


if __name__ == "__main__":
    main()
