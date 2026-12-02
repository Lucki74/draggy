import type { ReactNode } from "react";
import { Icon } from "./icons/Icon";
import { uiText } from "../i18n";

type TileSize = "sm" | "md" | "lg";

interface ImagePreviewProps {
    src: string;
    alt: string;
    onDelete?: () => void;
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
                    className="absolute -top-1.5 -end-1.5 p-0.5 rounded-full bg-surface-base border border-rule hover:bg-danger/10 hover:border-danger transition-colors opacity-0 group-hover:opacity-100 focus:opacity-100"
                    aria-label={uiText("remove")}
                >
                    <Icon name="x" size={10} />
                </button>
            )}
        </div>
    );
}

export function ImagePreview({ src, alt, onDelete, size = "md" }: ImagePreviewProps) {
    return (
        <MediaTile onDelete={onDelete} size={size}>
            {(className) => <img src={src} alt={alt} className={className} />}
        </MediaTile>
    );
}
