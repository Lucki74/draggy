import type { MouseEvent, ReactNode } from "react";
import { Icon } from "./icons/Icon";
import { uiFill, uiText } from "../i18n";

type TileSize = "sm" | "md" | "lg";

interface ImagePreviewProps {
    src: string;
    alt: string;
    onDelete?: () => void;
    /** Shows the picture large. */
    onOpen?: (event: MouseEvent<HTMLButtonElement>) => void;
    size?: TileSize;
}

const SIZE_CLASSES: Record<TileSize, string> = {
    sm: "w-16 h-16 max-w-[64px] max-h-[64px]",
    md: "w-[100px] h-[100px] max-w-[100px] max-h-[100px]",
    lg: "w-[100px] h-[100px] max-w-[100px] max-h-[100px]",
};

/** The square attachment tile. `children` gets the classes that size and frame the media. */
export function MediaTile({
    onDelete,
    size = "md",
    children,
}: {
    onDelete?: () => void;
    size?: TileSize;
    children: (className: string) => ReactNode;
}) {
    return (
        <div className="relative inline-block group shrink-0">
            {children(`rounded-lg object-cover border border-rule ${SIZE_CLASSES[size]}`)}
            {onDelete && (
                <button
                    type="button"
                    onClick={onDelete}
                    className="absolute before:absolute before:-inset-[5px] -top-1.5 -end-1.5 p-0.5 rounded-full bg-surface-base border border-rule hover:bg-danger/10 hover:border-danger transition-colors opacity-0 group-hover:opacity-100 focus:opacity-100"
                    aria-label={uiText("remove")}
                >
                    <Icon name="x" size={10} />
                </button>
            )}
        </div>
    );
}

/** Holds the place of a file that is still being read. */
export function ReadingTile({ name, onDelete }: { name: string; onDelete?: () => void }) {
    return (
        <MediaTile onDelete={onDelete}>
            {(className) => (
                <span
                    role="status"
                    title={uiFill("fileReading", { name })}
                    className={`${className} flex flex-col items-center justify-center gap-1.5 bg-surface-tint p-1.5 text-text-secondary`}
                >
                    <Icon name="circle-notch" size={20} className="animate-spin" />
                    <span className="sr-only">{uiFill("fileReading", { name })}</span>
                    <span aria-hidden="true" className="w-full truncate text-center text-[0.6875rem]">{name}</span>
                </span>
            )}
        </MediaTile>
    );
}

export function ImagePreview({ src, alt, onDelete, onOpen, size = "md" }: ImagePreviewProps) {
    return (
        <MediaTile onDelete={onDelete} size={size}>
            {(className) => {
                const picture = <img src={src} alt={alt} className={className} />;
                if (!onOpen) return picture;
                return (
                    <button
                        type="button"
                        onClick={onOpen}
                        title={alt}
                        aria-label={`${uiText("imageEnlarge")}: ${alt}`}
                        className="block cursor-zoom-in rounded-lg focus-visible:outline-2 focus-visible:outline-offset-2"
                    >
                        {picture}
                    </button>
                );
            }}
        </MediaTile>
    );
}
