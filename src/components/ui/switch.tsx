"use client";

// Wingo UI · MIT License · https://wingo-ui.com/legal/license#mit

import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentProps,
  type FocusEvent,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
  type ReactNode,
} from "react";
import * as SwitchPrimitive from "@radix-ui/react-switch";
import { AnimatePresence, animate, motion, useMotionValue } from "motion/react";
import { FieldMessage, useFieldContext, useFieldControl, useFormReset } from "@/components/ui/field";
import { Spinner } from "@/components/ui/spinner";
import { useControllableState } from "@/hooks/use-controllable-state";
import { gestures, springs, useMotionPreset, usePrefersReducedMotion, type MotionPreset } from "@/lib/motion";
import { colorVars, toneClasses, type Tone } from "@/lib/tones";
import { cn } from "@/lib/utils";
import { useDefaults } from "@/lib/ui-config";

export type SwitchSize = "sm" | "md" | "lg";
export type SwitchVariant = "default" | "card";
export type SwitchLabelPosition = "end" | "start";
export type SwitchSlot = "field" | "track" | "thumb" | "icon" | "content" | "label" | "description" | "error";
export type { Tone as SwitchTone };

// ---------- the track and the thumb: DESIGN 4 selection controls ----------

// 32x18 / 40x24 / 48x28px with a 2px inset, so the thumb is 14 / 20 / 24px
const TRACK_SIZES: Record<SwitchSize, string> = { sm: "h-[18px] w-8", md: "h-6 w-10", lg: "h-7 w-12" };
const THUMB_SIZES: Record<SwitchSize, string> = { sm: "size-3.5", md: "size-5", lg: "size-6" };

// px the thumb travels and its width: what the server renders with, measured again once mounted (a restyled track)
const GEOMETRY: Record<SwitchSize, { travel: number; thumb: number }> = {
  sm: { travel: 14, thumb: 14 },
  md: { travel: 16, thumb: 20 },
  lg: { travel: 20, thumb: 24 },
};

// icons in the thumb: 10 / 12 / 14px
const ICON_SIZES: Record<SwitchSize, string> = {
  sm: "[&_svg:not([class*='size-'])]:size-2.5",
  md: "[&_svg:not([class*='size-'])]:size-3",
  lg: "[&_svg:not([class*='size-'])]:size-3.5",
};

// the spinner's smallest size is 12px, so the small thumb scales it down
const SPINNER: Record<SwitchSize, { px: number; className?: string }> = {
  sm: { px: 12, className: "scale-[0.8]" },
  md: { px: 12 },
  lg: { px: 14 },
};

// centers the track on the label's first line, whatever its line height (the track inherits the row's font)
const TRACK_OFFSET: Record<SwitchSize, string> = {
  sm: "mt-[calc((1lh_-_18px)/2)]",
  md: "mt-[calc((1lh_-_24px)/2)]",
  lg: "mt-[calc((1lh_-_28px)/2)]",
};

// a 44px target around a bare track on touch
const HIT_AREA: Record<SwitchSize, string> = {
  sm: "pointer-coarse:after:absolute pointer-coarse:after:-inset-x-1.5 pointer-coarse:after:-inset-y-[13px]",
  md: "pointer-coarse:after:absolute pointer-coarse:after:-inset-x-1 pointer-coarse:after:-inset-y-2.5",
  lg: "pointer-coarse:after:absolute pointer-coarse:after:-inset-x-1 pointer-coarse:after:-inset-y-2",
};

// the fill fades in css; the thumb moves on motion (below), so nothing here transitions transform. pan-y: a horizontal
// drag on the track slides the thumb, a vertical one still scrolls the page
const TRACK =
  "relative inline-flex shrink-0 cursor-pointer touch-pan-y touch-pinch-zoom select-none items-center rounded-full bg-foreground/15 p-0.5 outline-hidden [-webkit-tap-highlight-color:transparent] transition-[background-color,box-shadow] duration-fast ease-smooth data-[state=checked]:bg-(--tone) disabled:cursor-not-allowed data-readonly:cursor-default data-loading:cursor-progress";

// the outline sits 2px off the track and follows the pill (cards draw it around the whole card instead)
const FOCUS = "focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-ring";

// hover only fires where hover exists, so a tap never leaves the track darkened
const HOVER_SELF = "data-[state=unchecked]:hover:bg-foreground/20";
const HOVER_ROW = "data-[state=unchecked]:group-hover/switch:bg-foreground/20";

// the field box's invalid ring (DESIGN 9), so an invalid switch reads like an invalid input next to it
const INVALID = "ring-2 ring-destructive/50";

// white in both themes; while checked it takes the tone's text color (dark on the white neutral track in dark mode).
// the icons are black on the white thumb because the thumb itself does not follow the theme. rtl mirrors the thumb, so
// the same translateX runs the other way; the icon layer mirrors back
const THUMB =
  "pointer-events-none relative block shrink-0 rounded-full bg-white text-black/50 shadow-raised transition-[background-color,color] duration-fast ease-smooth rtl:-scale-x-100 data-[state=checked]:bg-(--tone-foreground) data-[state=checked]:text-(--tone)";

// ---------- rows and cards (the checkbox's, so a settings form mixes both) ----------

// label type per size; the row carries it so the track can read 1lh
const TEXT: Record<SwitchSize, string> = { sm: "text-[13px]/[18px]", md: "text-sm/5", lg: "text-[15px]/6" };
const DESCRIPTION_TEXT: Record<SwitchSize, string> = { sm: "text-xs/4", md: "text-[13px]/[18px]", lg: "text-sm/5" };
const GAPS: Record<SwitchSize, string> = { sm: "gap-2.5", md: "gap-3", lg: "gap-3" };
// the error under an end row lines up with the label: track + gap
const INDENT: Record<SwitchSize, string> = { sm: "ps-[42px]", md: "ps-[52px]", lg: "ps-[60px]" };

// the whole row is the target; on touch it grows to 44px like an ios list row
const ROW =
  "group/switch relative flex min-w-0 cursor-pointer touch-manipulation select-none text-foreground [-webkit-tap-highlight-color:transparent] data-disabled:cursor-not-allowed data-disabled:opacity-50 data-readonly:cursor-default data-loading:cursor-progress pointer-coarse:min-h-11";

const CARD =
  "group/switch relative flex w-full min-w-0 cursor-pointer touch-manipulation select-none gap-3 rounded-2xl border border-foreground/10 bg-foreground/5 p-4 text-start text-foreground outline-hidden [-webkit-tap-highlight-color:transparent] [transition:background-color_var(--motion-duration-fast)_var(--motion-ease-out),border-color_var(--motion-duration-fast)_var(--motion-ease-out),box-shadow_var(--motion-duration-fast)_var(--motion-ease-out),scale_var(--motion-duration-snappy)_var(--motion-ease-snappy)] data-[state=checked]:border-transparent data-[state=checked]:ring-2 data-[state=checked]:ring-(--tone) data-disabled:cursor-not-allowed data-disabled:opacity-50 data-readonly:cursor-default data-loading:cursor-progress outline-offset-2 data-[state=checked]:outline-offset-4 has-[[data-slot=switch]:focus-visible]:outline-2 has-[[data-slot=switch]:focus-visible]:outline-solid has-[[data-slot=switch]:focus-visible]:outline-ring";
const CARD_LIVE = "hover:bg-foreground/[0.08] motion-safe:active:scale-[0.98] has-[a:active]:scale-100";
const CARD_INVALID = "border-destructive data-[state=checked]:ring-destructive/50";

const ICON_TILE =
  "inline-flex size-10 shrink-0 items-center justify-center rounded-[12px] bg-foreground/5 text-muted-foreground transition-colors duration-fast ease-smooth group-data-[state=checked]/switch:bg-(--tone-soft) group-data-[state=checked]/switch:text-(--tone-soft-foreground) [&_svg:not([class*='size-'])]:size-5";

// ---------- motion ----------

// how much wider the thumb gets while pressed, growing toward where it will go (the side it will leave stays put)
const STRETCH = 0.18;
// a touch waits this long before the thumb stretches, so a finger that starts a scroll never flashes it (ms)
const TOUCH_PRESS_DELAY = 90;
// a click that lands right after a drag is the drag's own click, not a new toggle (ms)
const DRAG_CLICK_WINDOW = 250;
// a failed save shakes the row sideways, like a wrong passcode
const SHAKE = [0, -4, 4, -2, 2, 0];

// icons swap with a crossfade and a small turn; reduced motion keeps only the fade
const ICON_SWAP: MotionPreset = {
  initial: { opacity: 0, scale: 0.5, rotate: -45 },
  animate: { opacity: 1, scale: 1, rotate: 0 },
  exit: { opacity: 0, scale: 0.5, rotate: 45, transition: { duration: 0.12 } },
  transition: springs.snappy,
};

const has = <T extends object>(map: T, key: unknown): key is keyof T =>
  typeof key === "string" && Object.prototype.hasOwnProperty.call(map, key);

// "", false, null and undefined are no message; true only marks the switch invalid
const isMessage = (node: ReactNode) => node !== undefined && node !== null && node !== false && node !== true && node !== "";

function isThenable(value: unknown): value is PromiseLike<unknown> {
  return typeof (value as PromiseLike<unknown> | undefined)?.then === "function";
}

const clamp01 = (value: number) => Math.min(1, Math.max(0, value));

function CheckGlyph() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={3.5} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <path d="M5 12.5l4.5 4.5L19 7.5" />
    </svg>
  );
}

function CrossGlyph() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={3.5} strokeLinecap="round" aria-hidden>
      <path d="M7 7l10 10M17 7L7 17" />
    </svg>
  );
}

// ---------- Switch ----------

export type SwitchProps = Omit<
  ComponentProps<typeof SwitchPrimitive.Root>,
  "checked" | "defaultChecked" | "onCheckedChange" | "color" | "children" | "asChild" | "value"
> & {
  checked?: boolean;
  defaultChecked?: boolean;
  // return a promise to save first: the switch flips at once, spins, ignores clicks until it settles, and a rejection
  // flips it back, shakes the row and shows errorText
  onCheckedChange?: (checked: boolean) => void | Promise<unknown>;
  // text beside the track; the whole row toggles
  label?: ReactNode;
  // a second line under the label, read as the switch's description
  description?: ReactNode;
  // a message under the row; a truthy error also marks the switch invalid
  error?: ReactNode;
  // shown under the row when an async change fails
  errorText?: ReactNode;
  required?: boolean;
  invalid?: boolean;
  disabled?: boolean;
  // shows the value, ignores clicks, keys and drags
  readOnly?: boolean;
  // a spinner in the thumb and clicks ignored, for a save you track yourself
  loading?: boolean;
  // track 32x18 / 40x24 / 48x28px, label 13 / 14 / 15px
  size?: SwitchSize;
  // the track while on: neutral (black / white), brand, success, warning, danger or info
  tone?: Tone;
  // any css color; replaces the tone, the thumb turns black or white by lightness
  color?: string;
  // start: label first, the switch at the end of a full-width row (settings lists, ios)
  labelPosition?: SwitchLabelPosition;
  // card: a bordered tile that takes a ring while on, with the switch at the top end
  variant?: SwitchVariant;
  // a check / x inside the thumb
  icons?: boolean;
  // custom thumb icons (a moon and a sun); unsized svgs follow the size (10 / 12 / 14px)
  checkedIcon?: ReactNode;
  uncheckedIcon?: ReactNode;
  // cards: the leading icon tile; rows: an icon, thumbnail or avatar before the text
  icon?: ReactNode;
  // submitted with the form while on (radix renders a hidden input inside a form)
  value?: string;
  classNames?: Partial<Record<SwitchSlot, string>>;
};

export function Switch({ ref, ...switchProps }: SwitchProps) {
  const {
    checked: checkedProp,
    defaultChecked = false,
    onCheckedChange,
    label,
    description,
    error,
    errorText = "Could not save. Try again.",
    required = false,
    invalid = false,
    disabled = false,
    readOnly = false,
    loading = false,
    size = "md",
    tone = "neutral",
    color,
    labelPosition = "end",
    variant = "default",
    icons = false,
    checkedIcon,
    uncheckedIcon,
    icon,
    name,
    value = "on",
    id: idProp,
    classNames,
    className,
    style,
    onClick,
    onKeyDown,
    onKeyUp,
    onBlur,
    onPointerDown,
    onPointerMove,
    onPointerUp,
    onPointerCancel,
    onPointerLeave,
    "aria-describedby": ariaDescribedBy,
    ...props
  } = useDefaults("switch", switchProps);
  const parent = useFieldContext();
  const own = useId();
  const reduced = usePrefersReducedMotion();
  const swap = useMotionPreset(ICON_SWAP);
  const s: SwitchSize = has(TRACK_SIZES, size) ? size : "md";
  const card = variant === "card";
  const start = !card && labelPosition === "start";

  const hasLabel = isMessage(label);
  const hasDescription = isMessage(description);
  const hasError = isMessage(error);

  // merges with a parent Field or FieldGroup (ids, disabled, invalid, readOnly) and warns about a second label inside
  // one; the label sits beside the track, so the hook never wraps it
  const field = useFieldControl({
    id: idProp,
    label: parent ? label : undefined,
    required,
    invalid: invalid || hasError || error === true,
    disabled,
    readOnly,
    size: s,
  });
  const id = field.id;
  // inside a Field the switch reuses its id, so its own label and messages get ids of their own
  const base = parent ? own : id;
  const labelId = `${base}-label`;
  const descriptionId = `${base}-description`;
  const errorId = `${base}-error`;

  const [checked, setChecked] = useControllableState({ value: checkedProp, defaultValue: defaultChecked });
  // the value an async change shows while it saves; null when nothing is pending
  const [pending, setPending] = useState<boolean | null>(null);
  const [failed, setFailed] = useState(false);
  const [pressed, setPressed] = useState(false);
  // bumped when a drag ends, so the thumb settles even when the value did not change
  const [settle, setSettle] = useState(0);

  const shown = pending ?? checked;
  const busy = loading || pending !== null;
  const live = !field.disabled && !field.readOnly;
  const interactive = live && !busy;
  const failure = failed && isMessage(errorText) ? errorText : null;
  const message = failure ?? (hasError ? error : null);
  const bare = !hasLabel && !hasDescription && !icon && !card && !hasError;

  const trackRef = useRef<HTMLButtonElement | null>(null);
  const thumbRef = useRef<HTMLSpanElement>(null);
  // bumped on every async change and on unmount, so a save that settles late is ignored
  const attempt = useRef(0);
  const armed = useRef(false);
  const lastDrag = useRef(0);
  const pressTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const drag = useRef<{ id: number; x: number; from: number; dir: number; active: boolean } | null>(null);
  const geometry = useRef(GEOMETRY[s]);

  // the thumb: pos runs 0 (off) to 1 (on) on a spring or under a finger, stretch 0 to 1 while pressed. x, scaleX and the
  // icons' counter-scale are derived from both, so the edge the thumb leaves stays put while it stretches
  const pos = useMotionValue(shown ? 1 : 0);
  const stretch = useMotionValue(0);
  const x = useMotionValue(shown ? GEOMETRY[s].travel : 0);
  const scaleX = useMotionValue(1);
  const iconScaleX = useMotionValue(1);
  const shakeX = useMotionValue(0);

  const sync = useCallback(() => {
    const { travel, thumb } = geometry.current;
    const p = pos.get();
    const k = 1 + stretch.get() * STRETCH;
    x.set(p * travel + ((1 - 2 * clamp01(p)) * (k - 1) * thumb) / 2);
    scaleX.set(k);
    iconScaleX.set(1 / k);
  }, [pos, stretch, x, scaleX, iconScaleX]);

  // a restyled track (classNames.track) moves the thumb as far as it really can
  const measure = useCallback(() => {
    const track = trackRef.current;
    const thumb = thumbRef.current;
    if (!track || !thumb) return;
    const styles = getComputedStyle(track);
    const inner = track.clientWidth - parseFloat(styles.paddingLeft) - parseFloat(styles.paddingRight);
    const width = thumb.offsetWidth;
    if (width > 0 && inner > width) geometry.current = { travel: inner - width, thumb: width };
  }, []);

  useEffect(() => {
    const offPos = pos.on("change", sync);
    const offStretch = stretch.on("change", sync);
    return () => {
      offPos();
      offStretch();
    };
  }, [pos, stretch, sync]);

  useLayoutEffect(() => {
    geometry.current = GEOMETRY[s];
    measure();
    sync();
  }, [s, measure, sync]);

  // the thumb follows the value on springs.snappy; under reduced motion it jumps
  useEffect(() => {
    if (drag.current?.active) return;
    const controls = animate(pos, shown ? 1 : 0, reduced ? { duration: 0 } : springs.snappy);
    return () => controls.stop();
  }, [pos, shown, settle, reduced]);

  useEffect(() => {
    const controls = animate(stretch, pressed && interactive && !reduced ? 1 : 0, reduced ? { duration: 0 } : springs.snappy);
    return () => controls.stop();
  }, [stretch, pressed, interactive, reduced]);

  useEffect(
    () => () => {
      attempt.current += 1;
      clearTimeout(pressTimer.current);
    },
    [],
  );

  // inside a form, a reset returns an uncontrolled switch to defaultChecked and drops a pending save
  useFormReset(trackRef, () => {
    attempt.current += 1;
    setPending(null);
    setFailed(false);
    setChecked(defaultChecked);
  });

  const fail = () => {
    setFailed(true);
    if (!reduced) animate(shakeX, SHAKE, { duration: 0.3, ease: "easeInOut" });
  };

  // every change goes through here: a click, Space or Enter (through radix) and the end of a drag
  const request = (next: boolean) => {
    if (!interactive || next === shown) return;
    setFailed(false);
    let result: unknown;
    try {
      result = onCheckedChange?.(next);
    } catch (reason) {
      fail();
      throw reason;
    }
    if (!isThenable(result)) {
      setChecked(next);
      return;
    }
    const current = ++attempt.current;
    const previous = shown;
    setPending(next);
    // uncontrolled flips now; a controlled value is the parent's to change, the switch shows pending meanwhile
    setChecked(next);
    result.then(
      () => {
        if (attempt.current !== current) return;
        setPending(null);
      },
      () => {
        if (attempt.current !== current) return;
        setPending(null);
        setChecked(previous);
        fail();
      },
    );
  };

  const setTrackRef = useCallback(
    (node: HTMLButtonElement | null) => {
      trackRef.current = node;
      if (typeof ref === "function") {
        const cleanup = ref(node);
        return () => {
          trackRef.current = null;
          if (typeof cleanup === "function") cleanup();
          else ref(null);
        };
      }
      if (ref) ref.current = node;
      return () => {
        trackRef.current = null;
        if (ref && typeof ref !== "function") ref.current = null;
      };
    },
    [ref],
  );

  // ---------- press: the thumb stretches while a pointer or Space holds the switch ----------

  const releasePress = () => {
    clearTimeout(pressTimer.current);
    setPressed(false);
  };

  const startPress = (event: PointerEvent<HTMLElement>) => {
    if (!interactive || event.button !== 0) return;
    clearTimeout(pressTimer.current);
    if (event.pointerType === "touch") pressTimer.current = setTimeout(() => setPressed(true), TOUCH_PRESS_DELAY);
    else setPressed(true);
  };

  const rowPress = {
    onPointerDown: startPress,
    onPointerUp: releasePress,
    onPointerCancel: releasePress,
    onPointerLeave: releasePress,
  };

  // ---------- drag: slide the thumb like on ios; past half way it commits ----------

  const startDrag = (event: PointerEvent<HTMLButtonElement>) => {
    if (!interactive || event.button !== 0) return;
    measure();
    const dir = getComputedStyle(event.currentTarget).direction === "rtl" ? -1 : 1;
    drag.current = { id: event.pointerId, x: event.clientX, from: pos.get(), dir, active: false };
  };

  const moveDrag = (event: PointerEvent<HTMLButtonElement>) => {
    const current = drag.current;
    if (!current || current.id !== event.pointerId) return;
    const dx = (event.clientX - current.x) * current.dir;
    // under the slop it is a tap, and the click that follows toggles
    if (!current.active) {
      if (Math.abs(dx) < gestures.slop) return;
      current.active = true;
      current.x += Math.sign(dx) * gestures.slop * current.dir;
      event.currentTarget.setPointerCapture(event.pointerId);
      pos.stop();
      clearTimeout(pressTimer.current);
      setPressed(true);
    }
    pos.set(clamp01(current.from + ((event.clientX - current.x) * current.dir) / geometry.current.travel));
  };

  const endDrag = (event: PointerEvent<HTMLButtonElement>, commit: boolean) => {
    const current = drag.current;
    if (!current || current.id !== event.pointerId) return;
    drag.current = null;
    if (!current.active) return;
    lastDrag.current = performance.now();
    if (commit) request(pos.get() >= 0.5);
    setSettle((n) => n + 1);
  };

  // ---------- radix wiring ----------

  const handleClick = (event: MouseEvent<HTMLButtonElement>) => {
    onClick?.(event);
    if (event.defaultPrevented) return;
    // radix skips its toggle when the event is prevented: read-only, busy, or the click a drag ends with
    if (!interactive || performance.now() - lastDrag.current < DRAG_CLICK_WINDOW) {
      event.preventDefault();
      return;
    }
    armed.current = true;
  };

  // radix also calls this when the form resets; only a click armed above is a change
  const handleCheckedChange = (next: boolean) => {
    if (!armed.current) return;
    armed.current = false;
    request(next);
  };

  const describedBy =
    [ariaDescribedBy, field.describedBy, !bare && hasDescription && descriptionId, !bare && message !== null && errorId]
      .filter(Boolean)
      .join(" ") || undefined;
  const state = shown ? "checked" : "unchecked";
  const toneClass = toneClasses[tone] ?? toneClasses.neutral;
  const colors = { ...colorVars(color), ...style };
  // one line (or a tile beside the text) centers, also in a taller row (a min-h-14 list row); a label with a description
  // top-aligns the track on its first line. the error sits outside the row, so it never re-centers anything
  const centered = !hasDescription || (!card && Boolean(icon));

  const showIcons = icons || checkedIcon != null || uncheckedIcon != null;
  const glyph = shown ? (checkedIcon ?? (icons ? <CheckGlyph /> : null)) : (uncheckedIcon ?? (icons ? <CrossGlyph /> : null));
  const iconKey = busy ? "busy" : showIcons && glyph ? state : null;

  const track = (
    <SwitchPrimitive.Root
      asChild
      ref={setTrackRef}
      id={id}
      checked={shown}
      onCheckedChange={handleCheckedChange}
      disabled={field.disabled}
      required={field.required}
      name={name}
      value={value}
      aria-labelledby={hasLabel && !parent ? labelId : undefined}
      aria-describedby={describedBy}
      aria-invalid={field.invalid || undefined}
      aria-readonly={field.readOnly || undefined}
      aria-busy={busy || undefined}
      data-slot="switch"
      data-size={s}
      data-tone={color ? "custom" : tone}
      data-invalid={field.invalid || undefined}
      data-readonly={field.readOnly || undefined}
      data-loading={busy || undefined}
      className={cn(
        TRACK,
        TRACK_SIZES[s],
        !bare && !centered && TRACK_OFFSET[s],
        !card && FOCUS,
        interactive && (bare ? HOVER_SELF : HOVER_ROW),
        field.invalid && INVALID,
        // rows dim as a whole; a bare track dims itself
        bare && [toneClass, HIT_AREA[s], "disabled:opacity-50", className],
        classNames?.track,
      )}
      style={bare ? colors : undefined}
      onClick={handleClick}
      onKeyDown={(event: KeyboardEvent<HTMLButtonElement>) => {
        onKeyDown?.(event);
        // like a native button, Space activates on release; hold it and the thumb stretches
        if (!event.defaultPrevented && event.key === " " && !event.repeat && interactive) setPressed(true);
      }}
      onKeyUp={(event: KeyboardEvent<HTMLButtonElement>) => {
        onKeyUp?.(event);
        if (event.key === " ") setPressed(false);
      }}
      onBlur={(event: FocusEvent<HTMLButtonElement>) => {
        onBlur?.(event);
        releasePress();
      }}
      onPointerDown={(event: PointerEvent<HTMLButtonElement>) => {
        onPointerDown?.(event);
        if (event.defaultPrevented) return;
        if (bare) startPress(event);
        startDrag(event);
      }}
      onPointerMove={(event: PointerEvent<HTMLButtonElement>) => {
        onPointerMove?.(event);
        moveDrag(event);
      }}
      onPointerUp={(event: PointerEvent<HTMLButtonElement>) => {
        onPointerUp?.(event);
        if (bare) releasePress();
        endDrag(event, true);
      }}
      onPointerCancel={(event: PointerEvent<HTMLButtonElement>) => {
        onPointerCancel?.(event);
        if (bare) releasePress();
        endDrag(event, false);
      }}
      onPointerLeave={(event: PointerEvent<HTMLButtonElement>) => {
        onPointerLeave?.(event);
        if (bare && !drag.current?.active) releasePress();
      }}
      {...props}
    >
      <motion.button style={bare ? { x: shakeX } : undefined}>
        <SwitchPrimitive.Thumb asChild>
          <motion.span ref={thumbRef} data-slot="switch-thumb" className={cn(THUMB, THUMB_SIZES[s], classNames?.thumb)} style={{ x, scaleX }}>
            <motion.span
              data-slot="switch-icon"
              aria-hidden
              className={cn("absolute inset-0 grid place-items-center rtl:-scale-x-100", ICON_SIZES[s], classNames?.icon)}
              style={{ scaleX: iconScaleX }}
            >
              <AnimatePresence initial={false}>
                {iconKey && (
                  <motion.span key={iconKey} {...swap} className="col-start-1 row-start-1 grid place-items-center">
                    {busy ? (
                      <Spinner data-slot="switch-spinner" aria-hidden size={SPINNER[s].px} className={SPINNER[s].className} />
                    ) : (
                      glyph
                    )}
                  </motion.span>
                )}
              </AnimatePresence>
            </motion.span>
          </motion.span>
        </SwitchPrimitive.Thumb>
      </motion.button>
    </SwitchPrimitive.Root>
  );

  // a switch without text (table cells, toolbars): name it with aria-label. a failed save still shakes, flips back and
  // is announced; wrap it in a Field (or give it a label) to show the message
  if (bare) {
    return (
      <>
        {track}
        <span data-slot="switch-status" role="status" className="sr-only">
          {failure}
        </span>
      </>
    );
  }

  const content =
    hasLabel || hasDescription ? (
      <span data-slot="switch-content" className={cn("flex min-w-0 flex-col gap-0.5", (start || card) && "flex-1", classNames?.content)}>
        {hasLabel && (
          <span data-slot="switch-label" id={labelId} className={cn("font-medium", classNames?.label)}>
            {label}
            {field.required && (
              <span data-slot="switch-required" aria-hidden className="ms-0.5 text-destructive-soft-foreground">
                *
              </span>
            )}
          </span>
        )}
        {hasDescription && (
          // hidden inside the label so it is not read twice; the switch points at it with aria-describedby
          <span
            data-slot="switch-description"
            id={descriptionId}
            aria-hidden
            className={cn("font-normal text-muted-foreground", DESCRIPTION_TEXT[s], classNames?.description)}
          >
            {description}
          </span>
        )}
      </span>
    ) : null;

  const iconNode = icon ? (
    <span data-slot="switch-leading" aria-hidden className={cn(card ? ICON_TILE : "inline-flex shrink-0")}>
      {icon}
    </span>
  ) : null;

  const shared = {
    htmlFor: id,
    "data-state": state,
    "data-variant": variant,
    "data-size": s,
    "data-disabled": field.disabled || undefined,
    "data-invalid": field.invalid || undefined,
    "data-readonly": field.readOnly || undefined,
    "data-loading": busy || undefined,
    style: { x: shakeX },
    ...rowPress,
  };

  return (
    <div
      data-slot="switch-wrapper"
      className={cn(toneClass, "flex min-w-0 flex-col", (card || start) && "w-full", className)}
      style={colors}
    >
      {card ? (
        <motion.label
          {...shared}
          data-slot="switch-card"
          className={cn(
            CARD,
            TEXT[s],
            centered ? "items-center" : "items-start",
            live && CARD_LIVE,
            field.invalid && CARD_INVALID,
            classNames?.field,
          )}
        >
          {iconNode}
          {content}
          {track}
        </motion.label>
      ) : (
        <motion.label
          {...shared}
          data-slot="switch-field"
          className={cn(
            ROW,
            TEXT[s],
            GAPS[s],
            centered ? "items-center" : "items-start",
            hasDescription || icon ? "pointer-coarse:py-2" : "pointer-coarse:py-3",
            start ? "w-full justify-between" : "w-fit max-w-full pointer-coarse:w-full",
            classNames?.field,
          )}
        >
          {start ? (
            <>
              {iconNode}
              {content}
              {track}
            </>
          ) : (
            <>
              {track}
              {iconNode}
              {content}
            </>
          )}
        </motion.label>
      )}
      {/* always mounted: the polite live region must exist before an error arrives for it to be announced */}
      <FieldMessage
        data-slot="switch-message"
        error={message}
        errorId={errorId}
        className={cn(!card && !start && INDENT[s])}
        classNames={{ error: classNames?.error }}
      />
    </div>
  );
}
