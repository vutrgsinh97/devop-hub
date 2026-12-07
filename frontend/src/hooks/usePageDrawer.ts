import { useRef, type KeyboardEvent } from "react";

function isTextField(target: EventTarget | null): boolean {
  return target instanceof Element && target.matches("input, textarea, [contenteditable]");
}

/**
 * The `SheetContent` props of a right drawer beside a page that stays usable.
 * `focusOpener` puts the focus back where the drawer was opened from.
 */
export function usePageDrawer(focusOpener: () => void) {
  const contentRef = useRef<HTMLDivElement>(null);

  // The default would focus a button, which the next Enter or Space would then press.
  function focusDrawer(event: Event) {
    event.preventDefault();
    contentRef.current?.focus();
  }

  // There is no trigger element for Radix to return to.
  function focusBack(event: Event) {
    event.preventDefault();
    focusOpener();
  }

  // Radix wraps Tab inside the content; stopping the event first lets the browser move on.
  // Events from portalled menus arrive here too and keep their own handling.
  function letTabLeave(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key !== "Tab") return;
    const target = event.target as Element;
    // A tab list must see Shift+Tab, or it sends the focus straight back to its tab. It is
    // never first in a drawer, so Radix has nothing to wrap there.
    if (event.shiftKey && target.closest('[role="tablist"]')) return;
    if (event.currentTarget.contains(target)) event.stopPropagation();
  }

  // Esc in a text field of the page belongs to that field.
  function keepOpenForPageFields(event: globalThis.KeyboardEvent) {
    const target = event.target as Node;
    if (isTextField(target) && !contentRef.current?.contains(target)) event.preventDefault();
  }

  return {
    ref: contentRef,
    // The app layout makes room for any such drawer by this attribute; the width is repeated there.
    "data-service-drawer": true,
    className: "gap-0 data-[side=right]:sm:w-1/2 data-[side=right]:sm:max-w-3xl",
    // Only X and Esc close it; clicks on the page act on the page.
    onInteractOutside: (event: Event) => event.preventDefault(),
    onOpenAutoFocus: focusDrawer,
    onCloseAutoFocus: focusBack,
    onEscapeKeyDown: keepOpenForPageFields,
    onKeyDownCapture: letTabLeave,
  };
}
