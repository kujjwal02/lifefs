// The page list on narrow screens: a native modal sheet from the right edge.
import { IconX } from "@tabler/icons-react";
import { type ReactNode, useEffect, useRef } from "react";

interface MenuSheetProps {
  readonly isOpen: boolean;
  readonly onClose: () => void;
  readonly children: ReactNode;
}

export function MenuSheet({ isOpen, onClose, children }: MenuSheetProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = dialog.current;
    if (isOpen && element?.open === false) {
      element.showModal();
    } else if (!isOpen && element?.open === true) {
      element.close();
    }
  }, [isOpen]);
  return (
    <dialog
      ref={dialog}
      onClose={onClose}
      aria-label="Pages"
      {...{ closedby: "any" }}
      className="sheet-dialog m-0 ml-auto h-dvh max-h-none w-[min(320px,86vw)] border-l border-hairline bg-surface p-6 text-ink"
    >
      <div className="mb-6 flex justify-end">
        <button
          type="button"
          onClick={onClose}
          aria-label="Close menu"
          className="grid size-9 place-items-center rounded-lg text-muted hover:text-ink"
        >
          <IconX size={18} stroke={1.75} aria-hidden="true" />
        </button>
      </div>
      {children}
    </dialog>
  );
}
