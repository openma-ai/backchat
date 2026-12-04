import type { SVGProps } from "react";

/** Backchat monochrome `[ ]` bracket mark. */
export function T3Wordmark(props: SVGProps<SVGSVGElement>) {
  return (
    <svg {...props} viewBox="0 0 96 64" xmlns="http://www.w3.org/2000/svg">
      <path d="M8 6H32V16H19V48H32V58H8V6ZM88 6H64V16H77V48H64V58H88V6Z" fill="currentColor" />
    </svg>
  );
}
