import { memo } from 'react';

interface ProgressBarProps {
  /** Progress percentage from 0 to 100. */
  value: number;
  /** Height Tailwind class (e.g. `h-1`, `h-1.5`, `h-2`). */
  heightClassName?: string;
  /** Track background Tailwind class. */
  trackClassName?: string;
  /** Fill bar Tailwind class. */
  fillClassName?: string;
  /** Transition Tailwind class for smooth GPU-composited scaling. */
  transitionClassName?: string;
  /** Additional classes for the outer track container. */
  className?: string;
}

function ProgressBar({
  value,
  heightClassName = 'h-1.5',
  trackClassName = 'bg-charcoal rounded-sm',
  fillClassName = 'bg-gold',
  transitionClassName = 'transition-transform duration-150 ease-out',
  className = '',
}: ProgressBarProps) {
  const clamped = Math.max(0, Math.min(100, value));
  const scale = clamped / 100;

  return (
    <div
      role="progressbar"
      aria-valuenow={Math.round(clamped)}
      aria-valuemin={0}
      aria-valuemax={100}
      className={`w-full ${heightClassName} ${trackClassName} overflow-hidden ${className}`.trim()}
    >
      <div
        className={`w-full h-full origin-left ${fillClassName} ${transitionClassName}`}
        style={{ transform: `scaleX(${scale})` }}
      />
    </div>
  );
}

export default memo(ProgressBar);
