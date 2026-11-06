import { useEffect, useRef, type ComponentPropsWithoutRef } from "react";
import { useInView, useMotionValue, useSpring } from "framer-motion";
import { cn } from "../../lib/utils";

export interface NumberTickerProps extends ComponentPropsWithoutRef<"span"> {
  value: number;
  startValue?: number;
  direction?: "up" | "down";
  delay?: number;
  decimalPlaces?: number;
  animate?: boolean;
}

export function NumberTicker({
  value,
  startValue = 0,
  direction = "up",
  delay = 0,
  className,
  decimalPlaces = 0,
  animate = true,
  ...props
}: NumberTickerProps) {
  const ref = useRef<HTMLSpanElement>(null);
  const motionValue = useMotionValue(direction === "down" ? value : startValue);
  const springValue = useSpring(motionValue, {
    damping: 24,
    stiffness: 220,
    mass: 0.8,
  });
  const isInView = useInView(ref, { once: true, margin: "0px" });

  const formatNumber = (val: number) => {
    return Intl.NumberFormat("en-US", {
      minimumFractionDigits: decimalPlaces,
      maximumFractionDigits: decimalPlaces,
    }).format(Number(val.toFixed(decimalPlaces)));
  };

  useEffect(() => {
    if (!animate) {
      motionValue.jump(value);
      if (ref.current) {
        ref.current.textContent = formatNumber(value);
      }
      return;
    }

    let timer: ReturnType<typeof setTimeout> | null = null;
    if (isInView) {
      timer = setTimeout(() => {
        motionValue.set(direction === "down" ? startValue : value);
      }, delay * 1000);
    }

    return () => {
      if (timer !== null) {
        clearTimeout(timer);
      }
    };
  }, [motionValue, isInView, delay, value, direction, startValue, animate, decimalPlaces]);

  useEffect(() => {
    if (!animate) {
      if (ref.current) {
        ref.current.textContent = formatNumber(value);
      }
      return;
    }

    // Initial display
    if (ref.current) {
      ref.current.textContent = formatNumber(motionValue.get());
    }

    const unsubscribe = springValue.on("change", (latest) => {
      if (ref.current) {
        ref.current.textContent = formatNumber(latest);
      }
    });

    return () => unsubscribe();
  }, [springValue, decimalPlaces, motionValue, animate, value]);

  if (!animate) {
    return (
      <span
        className={cn(
          "inline-block tracking-normal tabular-nums",
          className
        )}
        {...props}
      >
        {formatNumber(value)}
      </span>
    );
  }

  return (
    <span
      ref={ref}
      className={cn(
        "inline-block tracking-normal tabular-nums",
        className
      )}
      {...props}
    >
      {formatNumber(startValue)}
    </span>
  );
}
