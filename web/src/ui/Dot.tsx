import { DOT } from "../format";
import type { Color, SlotState } from "../types";

/** The one circular primitive: an 8px status dot in the four status colours. */
export function Dot({ color, pulse = false }: { color: Color; pulse?: boolean }) {
  return <span className={`h-2 w-2 shrink-0 rounded-full ${DOT[color]} ${pulse ? "animate-pulse-soft" : ""}`} />;
}

const SLOT_DOT: Record<SlotState, string> = {
  waiting: "border-[1.5px] border-gray-700 animate-pulse-soft",
  running: "border-2 border-green-700 border-t-transparent animate-spin motion-reduce:animate-none",
};

/** The dot of a card waiting for a test slot (a breathing ring) or running in one (a turning arc), in the 8px footprint. */
export function SlotDot({ slot }: { slot: SlotState }) {
  return <span className={`h-2 w-2 shrink-0 rounded-full ${SLOT_DOT[slot]}`} />;
}

// Red and yellow wait on the operator and outrank everything; then a slot look, then working green, else grey.
/** Card status dot derived from its hand light, test slot and working state. */
export function StatusDot({ light, slot = null, working = false }: { light: Color | null; slot?: SlotState | null; working?: boolean }) {
  if (light === "red" || light === "yellow") return <Dot color={light} />;
  if (slot !== null) return <SlotDot slot={slot} />;
  return <Dot color={working ? "green" : "grey"} pulse={working} />;
}
