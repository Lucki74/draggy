import React, { useId, useRef } from "react";
import { IconButton } from "./IconButton";
import { useModal } from "./modal";

export interface DialogProps {
    open: boolean;
    onClose: () => void;
    title: React.ReactNode;
    description?: React.ReactNode;
    children?: React.ReactNode;
    /** Buttons, end-aligned under the content. */
    actions?: React.ReactNode;
    closeLabel: string;
    width?: number;
    /** False keeps the dialog open on a click on the scrim, such as while it holds unsaved edits. */
    scrimCloses?: boolean;
    /** What gets the focus once the dialog closes, instead of whatever had it before. */
    returnTo?: React.RefObject<HTMLElement | null>;
}

/** Modal layer over a scrim. Focus moves in, Tab stays inside, Escape closes, and focus goes back
 * to whatever had it before the dialog opened. */
export function Dialog({ open, onClose, title, description, children, actions, closeLabel, width = 440, scrimCloses = true, returnTo }: DialogProps) {
    const titleId = useId();
    const descId = useId();
    const boxRef = useRef<HTMLDivElement>(null);
    useModal(open, boxRef, onClose, returnTo);

    if (!open) return null;

    return (
        <div className="fixed inset-0 z-[100] flex items-center justify-center p-4">
            <div className="absolute inset-0 bg-[var(--scrim)] fade-in" onClick={scrimCloses ? onClose : undefined} aria-hidden="true" />
            <div
                ref={boxRef}
                role="dialog"
                aria-modal="true"
                aria-labelledby={titleId}
                aria-describedby={description ? descId : undefined}
                tabIndex={-1}
                style={{ maxWidth: width }}
                className="relative w-full max-h-[85vh] overflow-y-auto rounded-lg bg-surface-base shadow-elev-1 p-6 outline-none float-in"
            >
                <div className="flex items-start gap-3">
                    <h2 id={titleId} className="flex-1 text-[1.125rem] leading-[1.625rem] font-semibold text-text-primary">
                        {title}
                    </h2>
                    <IconButton name="x" label={closeLabel} size="sm" onClick={onClose} className="-me-2 -mt-1" />
                </div>
                {description && (
                    <p id={descId} className="mt-1 text-[0.875rem] leading-5 text-text-secondary">
                        {description}
                    </p>
                )}
                {children && <div className="mt-4">{children}</div>}
                {actions && <div className="mt-6 flex flex-wrap justify-end gap-2">{actions}</div>}
            </div>
        </div>
    );
}
