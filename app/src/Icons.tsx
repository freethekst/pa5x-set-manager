// The app's own icons: plain monochrome line drawings on a 24 × 24 grid, coloured by the text around them.
import { Category } from "./api";

type Draw = React.ReactNode;

const stroke = { fill: "none", stroke: "currentColor", strokeWidth: 1.5, strokeLinecap: "round", strokeLinejoin: "round" } as const;

function Svg({ children, className }: { children: Draw; className?: string }) {
  return (
    <svg className={className ? `icon ${className}` : "icon"} viewBox="0 0 24 24" aria-hidden focusable="false" {...stroke}>
      {children}
    </svg>
  );
}

const TYPE: Record<Category, Draw> = {
  // two beamed notes
  styles: (
    <>
      <ellipse cx="7" cy="17.5" rx="2.6" ry="2" />
      <ellipse cx="17" cy="15.5" rx="2.6" ry="2" />
      <path d="M9.6 17.5V6.5l10-2v11M9.6 10l10-2" />
    </>
  ),
  // piano keys
  keyboard_sets: (
    <>
      <rect x="3" y="5.5" width="18" height="13" rx="1" />
      <path d="M9 12.5v6M15 12.5v6" />
      <rect x="7.5" y="5.5" width="3" height="7" />
      <rect x="13.5" y="5.5" width="3" height="7" />
    </>
  ),
  // four pads
  pads: (
    <>
      <rect x="4" y="4" width="7" height="7" rx="1" />
      <rect x="13" y="4" width="7" height="7" rx="1" />
      <rect x="4" y="13" width="7" height="7" rx="1" />
      <rect x="13" y="13" width="7" height="7" rx="1" />
    </>
  ),
  // a waveform
  sounds: <path d="M2.5 12h2.5l2-6 3.5 12 3-9 2 5.5 1.5-2.5h4.5" />,
  // a drum
  drum_kits: (
    <>
      <ellipse cx="12" cy="8.5" rx="8" ry="3" />
      <path d="M4 8.5v7c0 1.7 3.6 3 8 3s8-1.3 8-3v-7M8 11.2v6.9M16 11.2v6.9" />
    </>
  ),
  // layers
  multisamples: <path d="M12 4l8.5 4-8.5 4-8.5-4zM3.5 12l8.5 4 8.5-4M3.5 16l8.5 4 8.5-4" />,
  // a drum head seen from above
  drum_samples: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <circle cx="12" cy="12" r="3" />
    </>
  ),
  // sample bars
  samples: <path d="M4 10v4M8 7v10M12 4v16M16 8v8M20 10.5v3" />,
  // a book
  songbook: <path d="M5.5 4h11a2.5 2.5 0 0 1 2.5 2.5V20H8a2.5 2.5 0 0 1-2.5-2.5zM5.5 17.5A2.5 2.5 0 0 1 8 15h11M9.5 8h6" />,
};

export const TypeIcon = ({ category }: { category: Category }) => <Svg>{TYPE[category]}</Svg>;

export const FolderIcon = () => <Svg><path d="M3 7.5a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /></Svg>;
export const PinIcon = () => (
  <Svg>
    <path d="M12 21s-6-5.6-6-10.2a6 6 0 1 1 12 0C18 15.400 12 21 12 21z" />
    <circle cx="12" cy="10.8" r="2.2" />
  </Svg>
);
export const RootIcon = () => <Svg><path d="M4 11.5l8-7 8 7V20H4zM10 20v-5h4v5" /></Svg>;
export const UpIcon = () => <Svg><path d="M12 19V6M6.5 11.500l5.5-5.500 5.500 5.500" /></Svg>;
export const MenuIcon = () => <Svg><path d="M8 7h12M8 12h12M8 17h12M4 7h.01M4 12h.01M4 17h.01" /></Svg>;
export const TilesIcon = () => (
  <Svg>
    <rect x="4" y="4.500" width="7" height="4" />
    <rect x="13" y="4.500" width="7" height="4" />
    <rect x="4" y="10" width="7" height="4" />
    <rect x="13" y="10" width="7" height="4" />
    <rect x="4" y="15.500" width="7" height="4" />
    <rect x="13" y="15.500" width="7" height="4" />
  </Svg>
);
export const ListIcon = () => <Svg><path d="M4 6.500h16M4 10.500h16M4 14.500h16M4 18.500h16" /></Svg>;
export const ChevronIcon = ({ up }: { up: boolean }) => <Svg><path d={up ? "M6 14.500l6-6 6 6" : "M6 9.500l6 6 6-6"} /></Svg>;

/** A solid triangle for the page arrows. */
export function Arrow({ dir }: { dir: "left" | "right" | "up" | "down" }) {
  const d = { left: "M15.500 5v14L6 12z", right: "M8.500 5v14L18 12z", up: "M5 15.500h14L12 6z", down: "M5 8.500h14L12 18z" }[dir];
  return (
    <svg className="icon" viewBox="0 0 24 24" aria-hidden focusable="false">
      <path d={d} fill="currentColor" />
    </svg>
  );
}

/** Toolbar and menu icons, in the same line style. */
const TOOL = {
  new: <path d="M6 3.5h8l4 4v13H6zM14 3.5v4h4M12 11v6M9 14h6" />,
  open: <path d="M3 18.5V6.5a1 1 0 0 1 1-1h4.5l2 2H18a1 1 0 0 1 1 1v2M3 18.5l2.6-7a1 1 0 0 1 .9-.6H21l-2.8 7.6H3z" />,
  save: <path d="M5 4h11l3 3v13H5zM8 4v5h7V4M8 20v-6h8v6" />,
  copyFrom: <path d="M9 4h10v12H9zM5 8v12h10M3 12h6M6.5 9.5 9 12l-2.5 2.5" />,
  clean: <path d="M14 4l6 6-9 9H6.5L4 16.5zM9 9l6 6M13 20h7" />,
  export: <path d="M12 4v11M7.5 10.5 12 15l4.5-4.5M4 16v3.5h16V16" />,
  undo: <path d="M9 7 4.5 11.5 9 16M5 11.5h9a5 5 0 0 1 0 10h-2" />,
  redo: <path d="M15 7l4.5 4.5L15 16M19 11.5h-9a5 5 0 0 0 0 10h2" />,
  search: <path d="M10.5 17a6.5 6.5 0 1 0 0-13 6.5 6.5 0 0 0 0 13zM15.5 15.5 20 20" />,
  folderPlus: <path d="M3 7.5a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM12 10.5v5M9.5 13h5" />,
  close: <path d="M6 6l12 12M18 6 6 18" />,
  warn: <path d="M12 4 2.5 20h19zM12 10v4.5M12 17.2v.1" />,
  lock: <path d="M7 11V8a5 5 0 0 1 10 0v3M5.5 11h13v9h-13z" />,
};
export type ToolName = keyof typeof TOOL;
export const ToolIcon = ({ name }: { name: ToolName }) => <Svg>{TOOL[name]}</Svg>;
