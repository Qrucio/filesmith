import { useEffect, useRef, type PointerEvent, type RefObject } from "react";
import { haptic } from "./haptics";

type DragState = {
  pointerId: number;
  startY: number;
  lastY: number;
  lastT: number;
  velocity: number;
  dragging: boolean;
  offset: number;
};

/**
 * Provides 1:1 vertical drag-to-dismiss behavior for `<dialog>` elements presented
 * as bottom sheets on narrow viewports (`max-width: 740px`).
 */
export function useSheetDrag(ref: RefObject<HTMLDialogElement | null>) {
  const dragRef = useRef<DragState | null>(null);
  const cancelCloseRef = useRef<(() => void) | null>(null);
  const snapTimerRef = useRef(0);

  useEffect(() => {
    return () => {
      cancelCloseRef.current?.();
      window.clearTimeout(snapTimerRef.current);
    };
  }, []);

  const onPointerDown = (e: PointerEvent<HTMLDialogElement>) => {
    const dialog = ref.current;
    if (!dialog || !window.matchMedia("(max-width: 740px)").matches) return;
    if (e.pointerType === "mouse" && e.button !== 0) return;
    if (e.target === dialog) return;
    const target = e.target instanceof Element ? e.target : null;
    if (target?.closest("button, input, textarea, select, a, label")) return;
    const onHandle = !!target?.closest(".sheet-handle");
    if (dialog.scrollTop > 0 && !onHandle) return;

    if (cancelCloseRef.current) return;
    window.clearTimeout(snapTimerRef.current);
    const currentY = Math.max(0, new DOMMatrix(getComputedStyle(dialog).transform).m42);
    dragRef.current = {
      pointerId: e.pointerId,
      startY: e.clientY - currentY,
      lastY: e.clientY,
      lastT: performance.now(),
      velocity: 0,
      dragging: onHandle,
      offset: currentY,
    };
    if (onHandle) {
      try {
        dialog.setPointerCapture(e.pointerId);
      } catch {
        /* Ignore capture errors */
      }
      dialog.style.transition = "none";
      if (currentY > 0) dialog.style.transform = `translateY(${currentY}px)`;
    }
  };

  const onPointerMove = (e: PointerEvent<HTMLDialogElement>) => {
    const dialog = ref.current;
    const drag = dragRef.current;
    if (!dialog || !drag || drag.pointerId !== e.pointerId) return;
    const dy = e.clientY - drag.startY;
    if (!drag.dragging) {
      if (dy > 6 && dialog.scrollTop <= 0) {
        drag.dragging = true;
        try {
          dialog.setPointerCapture(e.pointerId);
        } catch {
          /* Ignore capture errors */
        }
        dialog.style.transition = "none";
      } else if (dy < -6) {
        dragRef.current = null;
        return;
      } else {
        return;
      }
    }
    const now = performance.now();
    const dt = now - drag.lastT;
    if (dt > 0) drag.velocity = (e.clientY - drag.lastY) / dt;
    drag.lastY = e.clientY;
    drag.lastT = now;
    const offset = dy > 0 ? dy : 0;
    drag.offset = offset;
    dialog.style.transform = `translateY(${offset}px)`;
  };

  const onPointerUp = (e: PointerEvent<HTMLDialogElement>) => {
    const dialog = ref.current;
    const drag = dragRef.current;
    if (!dialog || !drag || drag.pointerId !== e.pointerId) return;
    dragRef.current = null;
    if (dialog.hasPointerCapture(e.pointerId)) dialog.releasePointerCapture(e.pointerId);
    if (!drag.dragging) return;

    dialog.style.transition = "";
    void dialog.offsetHeight;

    const shouldClose = e.type === "pointerup" && (drag.offset > 80 || drag.velocity > 0.5);
    if (shouldClose) {
      haptic.snap();
      if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
        dialog.style.transform = "";
        if (dialog.open) dialog.close();
        return;
      }
      dialog.style.transform = "translateY(100%)";
      const finish = () => {
        cancelCloseRef.current = null;
        dialog.removeEventListener("transitionend", onEnd);
        window.clearTimeout(timer);
        dialog.style.transform = "";
        if (dialog.open) dialog.close();
      };
      const onEnd = (ev: TransitionEvent) => {
        if (ev.target === dialog && ev.propertyName === "transform") finish();
      };
      const timer = window.setTimeout(finish, 340);
      cancelCloseRef.current = () => {
        cancelCloseRef.current = null;
        dialog.removeEventListener("transitionend", onEnd);
        window.clearTimeout(timer);
      };
      dialog.addEventListener("transitionend", onEnd);
      return;
    }

    dialog.style.transform = "translateY(0)";
    snapTimerRef.current = window.setTimeout(() => {
      if (dialog.style.transform === "translateY(0)") dialog.style.transform = "";
    }, 340);
  };

  return {
    onPointerDown,
    onPointerMove,
    onPointerUp,
    onPointerCancel: onPointerUp,
  };
}
