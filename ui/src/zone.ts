/**
 * Zones in the board view: picking the zone under the cursor, closing an
 * outline being drawn, listing the nets a zone can pour, describing zones
 * for screen readers, and reading the
 * zone dialog's fields into the settings the core checks. All geometry is in
 * board nanometers.
 */
import type { BoardFootprint } from "./bindings/BoardFootprint";
import type { BoardTrack } from "./bindings/BoardTrack";
import type { BoardVia } from "./bindings/BoardVia";
import type { BoardZone } from "./bindings/BoardZone";
import type { Xy } from "./bindings/Xy";
import type { ZoneConnection } from "./bindings/ZoneConnection";
import type { ZoneProperties } from "./bindings/ZoneProperties";
import { parseMm } from "./boardSetup";
import { NM_PER_MM, type ScreenPoint, formatMm } from "./viewport";

/** Screen pixels around a draft's first corner where a click closes the outline. */
export const ZONE_CLOSE_PX = 8;
/** The highest priority the core accepts. */
export const MAX_ZONE_PRIORITY = 1000;
/** The longest zone name the core accepts, in characters. */
export const MAX_ZONE_NAME_CHARS = 256;
/** The largest zone length the core accepts: 25 mm. */
const MAX_ZONE_LENGTH_NM = 25 * NM_PER_MM;

const INVALID_NUMBER = "Invalid millimeter number.";
const NOT_POSITIVE = "Must be greater than 0.";
const NEGATIVE = "Must be 0 or more.";
const TOO_LARGE = "Must be at most 25 mm.";
const BAD_PRIORITY = `Must be a whole number from 0 to ${MAX_ZONE_PRIORITY}.`;
const LONG_NAME = `Must be at most ${MAX_ZONE_NAME_CHARS} characters.`;

/** KiCad 10's settings for a new zone. */
export const ZONE_DEFAULTS = {
  connection: "thermal",
  clearanceNm: NM_PER_MM / 2,
  minThicknessNm: NM_PER_MM / 4,
  thermalGapNm: NM_PER_MM / 2,
  thermalSpokeNm: NM_PER_MM / 2,
} as const;

/** The point on the board grid nearest `point`. */
export function snapToGrid(point: ScreenPoint, gridNm: number): Xy {
  return [
    Math.round(point.x / gridNm) * gridNm,
    Math.round(point.y / gridNm) * gridNm,
  ];
}

/** Whether `point` is inside the polygon through `points`, by the even-odd rule. */
export function insidePolygon(point: ScreenPoint, points: Xy[]): boolean {
  let inside = false;
  let previous = points[points.length - 1];
  for (const current of points) {
    if (previous === undefined) {
      break;
    }
    const [x1, y1] = previous;
    const [x2, y2] = current;
    const startsAbove = y1 > point.y;
    const endsAbove = y2 > point.y;
    if (startsAbove !== endsAbove) {
      const crossX = x1 + ((point.y - y1) * (x2 - x1)) / (y2 - y1);
      if (point.x < crossX) {
        inside = !inside;
      }
    }
    previous = current;
  }
  return inside;
}

/** The distance from `point` to the segment from `a` to `b`. */
function segmentDistance(point: ScreenPoint, a: Xy, b: Xy): number {
  const dx = b[0] - a[0];
  const dy = b[1] - a[1];
  const lengthSquared = dx * dx + dy * dy;
  const t =
    lengthSquared === 0
      ? 0
      : ((point.x - a[0]) * dx + (point.y - a[1]) * dy) / lengthSquared;
  const along = Math.max(0, Math.min(1, t));
  return Math.hypot(
    point.x - (a[0] + along * dx),
    point.y - (a[1] + along * dy),
  );
}

/** Whether `point` is within `toleranceNm` of an edge of the polygon through `points`. */
function nearOutline(point: ScreenPoint, points: Xy[], toleranceNm: number) {
  return points.some((corner, index) => {
    const next = points[(index + 1) % points.length] ?? corner;
    return segmentDistance(point, corner, next) <= toleranceNm;
  });
}

/**
 * The zone under `point` on a shown layer: inside its outline or within
 * `toleranceNm` of an edge. Later zones in the file are on top.
 */
export function findZoneAt(
  zones: BoardZone[],
  point: ScreenPoint,
  toleranceNm: number,
  visibleLayers: ReadonlySet<string>,
): BoardZone | null {
  for (let index = zones.length - 1; index >= 0; index -= 1) {
    const zone = zones[index];
    if (!zone || !zone.layers.some((layer) => visibleLayers.has(layer))) {
      continue;
    }
    if (
      insidePolygon(point, zone.outline) ||
      nearOutline(point, zone.outline, toleranceNm)
    ) {
      return zone;
    }
  }
  return null;
}

/** Whether a click at `point` closes a draft through `corners`: on its first corner, with at least three. */
export function closesZone(
  corners: Xy[],
  point: Xy,
  toleranceNm: number,
): boolean {
  const [first] = corners;
  if (first === undefined || corners.length < 3) {
    return false;
  }
  return Math.hypot(point[0] - first[0], point[1] - first[1]) <= toleranceNm;
}

/** The nets on the board's pads, tracks, vias, and zones, sorted. */
export function boardNets(board: {
  footprints: BoardFootprint[];
  tracks: BoardTrack[];
  vias: BoardVia[];
  zones: BoardZone[];
}): string[] {
  const nets = new Set<string>();
  const add = (net: string | null) => {
    if (net !== null && net !== "") {
      nets.add(net);
    }
  };
  for (const footprint of board.footprints) {
    footprint.pads.forEach((pad) => add(pad.net));
  }
  board.tracks.forEach((track) => add(track.net));
  board.vias.forEach((via) => add(via.net));
  board.zones.forEach((zone) => add(zone.net));
  return [...nets].sort((a, b) => a.localeCompare(b));
}

/** How a zone reads in the screen reader list. */
export function describeZone(zone: BoardZone): string {
  const layers = zone.layers.join(", ");
  if (zone.keepout) {
    return `Keepout zone on ${layers}`;
  }
  const net = zone.net ?? "No net";
  const name = zone.name ? ` ${zone.name}` : "";
  return `${net} zone${name} on ${layers}, priority ${zone.priority}`;
}

/** The zone dialog's fields as typed. An empty net is no net. */
export interface ZoneFields {
  net: string;
  name: string;
  layer: string;
  priority: string;
  connection: ZoneConnection;
  clearance: string;
  minThickness: string;
  thermalGap: string;
  thermalSpoke: string;
  keepout: boolean;
}

/** The fields that can carry a validation message. */
export type ZoneFieldKey =
  | "name"
  | "priority"
  | "clearance"
  | "minThickness"
  | "thermalGap"
  | "thermalSpoke";

export type ZoneMessages = Partial<Record<ZoneFieldKey, string>>;

/** The settings the fields read as, `null` while any has a message, and the messages. */
export interface ReadZone {
  zone: ZoneProperties | null;
  messages: ZoneMessages;
}

/** The fields for editing `zone`, or for a new zone on `layer` of `net`. */
export function zoneFields(
  zone: BoardZone | null,
  layer: string,
  net: string | null,
): ZoneFields {
  if (zone === null) {
    return {
      net: net ?? "",
      name: "",
      layer,
      priority: "0",
      connection: ZONE_DEFAULTS.connection,
      clearance: formatMm(ZONE_DEFAULTS.clearanceNm),
      minThickness: formatMm(ZONE_DEFAULTS.minThicknessNm),
      thermalGap: formatMm(ZONE_DEFAULTS.thermalGapNm),
      thermalSpoke: formatMm(ZONE_DEFAULTS.thermalSpokeNm),
      keepout: false,
    };
  }
  return {
    net: zone.net ?? "",
    name: zone.name ?? "",
    layer: zone.layers[0] ?? layer,
    priority: String(zone.priority),
    connection: zone.connection,
    clearance: formatMm(zone.clearanceNm),
    minThickness: formatMm(zone.minThicknessNm),
    thermalGap: formatMm(zone.thermalGapNm),
    thermalSpoke: formatMm(zone.thermalSpokeNm),
    keepout: zone.keepout,
  };
}

/** Reads a length in millimeters up to 25 mm; 0 is allowed only when `zeroAllowed`. */
function readLength(
  text: string,
  zeroAllowed: boolean,
): { nm: number; message: string | null } {
  const nm = parseMm(text);
  if (nm === null) {
    return { nm: 0, message: INVALID_NUMBER };
  }
  if (nm < 0 || (nm === 0 && !zeroAllowed)) {
    return { nm: 0, message: zeroAllowed ? NEGATIVE : NOT_POSITIVE };
  }
  if (nm > MAX_ZONE_LENGTH_NM) {
    return { nm: 0, message: TOO_LARGE };
  }
  return { nm, message: null };
}

/** Reads the dialog's fields into zone settings, with a message for each that doesn't read. */
export function readZoneFields(fields: ZoneFields): ReadZone {
  const messages: ZoneMessages = {};
  const priorityText = fields.priority.trim();
  const priority = /^\d+$/.test(priorityText) ? Number(priorityText) : NaN;
  if (!(priority >= 0 && priority <= MAX_ZONE_PRIORITY)) {
    messages.priority = BAD_PRIORITY;
  }
  const name = fields.name.trim();
  if ([...name].length > MAX_ZONE_NAME_CHARS) {
    messages.name = LONG_NAME;
  }
  const clearance = readLength(fields.clearance, true);
  const minThickness = readLength(fields.minThickness, false);
  const thermalGap = readLength(fields.thermalGap, false);
  const thermalSpoke = readLength(fields.thermalSpoke, false);
  const lengths = { clearance, minThickness, thermalGap, thermalSpoke };
  for (const [key, { message }] of Object.entries(lengths)) {
    if (message !== null) {
      messages[key as ZoneFieldKey] = message;
    }
  }
  if (Object.keys(messages).length > 0) {
    return { zone: null, messages };
  }
  const zone: ZoneProperties = {
    net: fields.keepout || fields.net === "" ? null : fields.net,
    name: name === "" ? null : name,
    layer: fields.layer,
    priority,
    connection: fields.connection,
    clearanceNm: clearance.nm,
    minThicknessNm: minThickness.nm,
    thermalGapNm: thermalGap.nm,
    thermalSpokeNm: thermalSpoke.nm,
    keepout: fields.keepout,
  };
  return { zone, messages };
}

/** The settings `zone` already has, to tell whether the dialog changed anything. */
export function zoneProperties(zone: BoardZone): ZoneProperties {
  return {
    net: zone.keepout ? null : zone.net,
    name: zone.name,
    layer: zone.layers[0] ?? "",
    priority: zone.priority,
    connection: zone.connection,
    clearanceNm: zone.clearanceNm,
    minThicknessNm: zone.minThicknessNm,
    thermalGapNm: zone.thermalGapNm,
    thermalSpokeNm: zone.thermalSpokeNm,
    keepout: zone.keepout,
  };
}

/** Whether two zone settings are the same. */
export function sameZoneProperties(
  a: ZoneProperties,
  b: ZoneProperties,
): boolean {
  return (Object.keys(a) as (keyof ZoneProperties)[]).every(
    (key) => a[key] === b[key],
  );
}
