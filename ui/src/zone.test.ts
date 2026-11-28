/**
 * Tests for the board view's zone helpers: grid snapping, hit testing,
 * closing an outline, the nets a zone can pour, screen reader text, and
 * reading the zone dialog's fields.
 */
import { describe, expect, it } from "vitest";
import type { BoardZone } from "./bindings/BoardZone";
import { resistorFootprint } from "./testData";
import {
  boardNets,
  closesZone,
  describeZone,
  findZoneAt,
  insidePolygon,
  readZoneFields,
  sameZoneProperties,
  snapToGrid,
  zoneFields,
  zoneProperties,
} from "./zone";

const SQUARE: [number, number][] = [
  [0, 0],
  [10, 0],
  [10, 10],
  [0, 10],
];

/** A GND zone on F.Cu over `SQUARE`, with KiCad's default settings. */
function zone(overrides: Partial<BoardZone> = {}): BoardZone {
  return {
    uuid: "zone-1",
    net: "GND",
    name: null,
    layers: ["F.Cu"],
    outline: SQUARE,
    priority: 0,
    connection: "thermal",
    clearanceNm: 500_000,
    minThicknessNm: 250_000,
    thermalGapNm: 500_000,
    thermalSpokeNm: 500_000,
    keepout: false,
    fills: [],
    ...overrides,
  };
}

describe("snapToGrid", () => {
  it("rounds each coordinate to the nearest grid line", () => {
    expect(snapToGrid({ x: 14, y: -16 }, 10)).toEqual([10, -20]);
  });
});

describe("insidePolygon", () => {
  it("tells inside from outside by the even-odd rule", () => {
    expect(insidePolygon({ x: 5, y: 5 }, SQUARE)).toBe(true);
    expect(insidePolygon({ x: 15, y: 5 }, SQUARE)).toBe(false);
    expect(insidePolygon({ x: 5, y: 5 }, [])).toBe(false);
  });
});

describe("findZoneAt", () => {
  const front = new Set(["F.Cu"]);

  it("picks the topmost zone inside or near its outline on a shown layer", () => {
    const lower = zone();
    const upper = zone({ uuid: "zone-2" });
    expect(findZoneAt([lower, upper], { x: 5, y: 5 }, 1, front)).toBe(upper);
    expect(findZoneAt([lower], { x: 10.5, y: 5 }, 1, front)).toBe(lower);
    expect(findZoneAt([lower], { x: 12, y: 5 }, 1, front)).toBeNull();
  });

  it("leaves out zones on hidden layers", () => {
    const back = zone({ layers: ["B.Cu"] });
    expect(findZoneAt([back], { x: 5, y: 5 }, 1, front)).toBeNull();
  });
});

describe("closesZone", () => {
  it("closes on the first corner once there are three", () => {
    expect(closesZone(SQUARE.slice(0, 3), [1, 1], 2)).toBe(true);
    expect(closesZone(SQUARE.slice(0, 3), [5, 5], 2)).toBe(false);
    expect(closesZone(SQUARE.slice(0, 2), [0, 0], 2)).toBe(false);
  });
});

describe("boardNets", () => {
  it("lists every named net once, sorted", () => {
    const nets = boardNets({
      footprints: [resistorFootprint()],
      tracks: [
        {
          uuid: "track-1",
          start: [0, 0],
          end: [1, 0],
          widthNm: 200_000,
          layer: "F.Cu",
          net: "VIN",
        },
      ],
      vias: [],
      zones: [zone(), zone({ uuid: "zone-2", net: null, keepout: true })],
    });
    expect(nets).toEqual(["/OUT", "GND", "VIN"]);
  });
});

describe("describeZone", () => {
  it("names the net, the zone, its layers, and its priority", () => {
    expect(describeZone(zone({ name: "Pour", priority: 2 }))).toBe(
      "GND zone Pour on F.Cu, priority 2",
    );
    expect(describeZone(zone({ net: null }))).toBe(
      "No net zone on F.Cu, priority 0",
    );
    expect(describeZone(zone({ net: null, keepout: true }))).toBe(
      "Keepout zone on F.Cu",
    );
  });
});

describe("readZoneFields", () => {
  it("reads a new zone's defaults into settings", () => {
    const fields = zoneFields(null, "B.Cu", "GND");
    expect(readZoneFields(fields)).toEqual({
      zone: {
        net: "GND",
        name: null,
        layer: "B.Cu",
        priority: 0,
        connection: "thermal",
        clearanceNm: 500_000,
        minThicknessNm: 250_000,
        thermalGapNm: 500_000,
        thermalSpokeNm: 500_000,
        keepout: false,
      },
      messages: {},
    });
  });

  it("round-trips a placed zone's settings unchanged", () => {
    const placed = zone({ name: "Pour", priority: 3 });
    const read = readZoneFields(zoneFields(placed, "F.Cu", null));
    expect(read.zone).not.toBeNull();
    expect(sameZoneProperties(read.zone!, zoneProperties(placed))).toBe(true);
  });

  it("explains each field that doesn't read", () => {
    const fields = {
      ...zoneFields(null, "F.Cu", null),
      name: "x".repeat(257),
      priority: "1001",
      clearance: "-1",
      minThickness: "0",
      thermalGap: "26",
      thermalSpoke: "wide",
    };
    expect(readZoneFields(fields)).toEqual({
      zone: null,
      messages: {
        name: "Must be at most 256 characters.",
        priority: "Must be a whole number from 0 to 1000.",
        clearance: "Must be 0 or more.",
        minThickness: "Must be greater than 0.",
        thermalGap: "Must be at most 25 mm.",
        thermalSpoke: "Invalid millimeter number.",
      },
    });
  });

  it("drops the net of a keepout area", () => {
    const fields = { ...zoneFields(null, "F.Cu", "GND"), keepout: true };
    expect(readZoneFields(fields).zone?.net).toBeNull();
  });
});
