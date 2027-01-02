import { Icon, Popover } from "../ui";
import { SandboxGitNotice, SandboxNotice } from "./SandboxNotice";
import { useSandboxAlert } from "../app/sandbox";
import type { WorkContext } from "./Composer";

interface WorkTabProps {
    work: WorkContext;
    /** Share of the context window in use, 0 to 100, where it is known. */
    percent?: number;
    /** Reasons the turn may not run as expected, besides the sandbox: an unavailable model, a model without tools. */
    warnings: string[];
    yolo: boolean;
    t: (key: string) => string;
}

const TAB =
    "inline-flex max-w-full min-w-0 items-center gap-1.5 h-7 px-2.5 -mb-px rounded-t-[10px] border border-b-0 border-rule bg-surface-base font-mono text-[0.75rem] leading-none transition-colors duration-120 hover:bg-surface-raised focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus aria-expanded:bg-surface-raised";

/** The Code composer's tab on the card's top edge: folder, branch and context, or what needs attention. */
export function WorkTab({ work, percent, warnings, yolo, t }: WorkTabProps) {
    const sandbox = useSandboxAlert(yolo);
    const reasons = [...(sandbox ? [t("sandboxTab")] : []), ...warnings];
    const warn = reasons.length > 0;
    const title = warn ? `${reasons.join(". ")}. ${work.folder}` : work.folder;
    const content = (
        <>
            {warn ? (
                <>
                    <Icon name="warning" size={14} className="shrink-0" />
                    <span className="min-w-0 truncate">{reasons[0]}</span>
                </>
            ) : (
                <>
                    <span className="min-w-0 truncate">{work.folder}</span>
                    {work.branch && (
                        <span className="inline-flex min-w-0 items-center gap-1 text-text-secondary">
                            <Icon name="git-branch" size={14} className="shrink-0" />
                            <span className="min-w-0 truncate">{work.branch}</span>
                        </span>
                    )}
                </>
            )}
            {/* Next to a warning the number would read as its progress. */}
            {!warn && percent !== undefined && <span className="shrink-0 text-text-tertiary tabular-nums">{Math.round(percent)}%</span>}
        </>
    );
    const tone = warn ? "text-warn" : "text-text-primary";
    const switcher = Boolean(work.onSelectProject && work.projects);
    if (!switcher && !warn) {
        return (
            <button type="button" data-testid="work-tab" title={title} onClick={work.onShow} className={`${TAB} ${tone}`}>
                {content}
            </button>
        );
    }
    return (
        <Popover
            label={t("projects")}
            side="top"
            align="start"
            anchorClassName="inline-flex min-w-0 max-w-full"
            className="w-72 p-1.5 flex flex-col gap-0.5"
            trigger={(props) => (
                <button {...props} type="button" data-testid="work-tab" data-warn={warn || undefined} title={title} className={`${TAB} ${tone}`}>
                    {content}
                </button>
            )}
        >
            {(close) => (
                <>
                    {warn && (
                        <div className="flex flex-col gap-1 px-1 pt-1 text-[0.8125rem]">
                            {warnings.map((reason) => (
                                <p key={reason} className="flex items-start gap-1.5 text-text-secondary">
                                    <Icon name="warning" size={14} className="mt-0.5 shrink-0 text-warn" />
                                    {reason}
                                </p>
                            ))}
                            <SandboxNotice
                                t={t}
                                yolo={yolo}
                                onOpenSettings={
                                    work.onSandboxSettings &&
                                    (() => {
                                        close();
                                        work.onSandboxSettings?.();
                                    })
                                }
                            />
                            <SandboxGitNotice t={t} />
                        </div>
                    )}
                    {switcher && (
                        <div className="max-h-56 overflow-y-auto flex flex-col gap-0.5">
                            {work.projects!.map((project) => {
                                const current = project.id === work.activeProjectId;
                                return (
                                    <button
                                        key={project.id}
                                        type="button"
                                        aria-current={current || undefined}
                                        onClick={() => {
                                            close();
                                            if (!current) work.onSelectProject!(project.id);
                                        }}
                                        className={`w-full flex items-center gap-2 px-2 py-1 rounded-xs text-start text-[0.8125rem] transition-colors hover:bg-surface-raised ${current ? "bg-surface-tint font-medium" : ""}`}
                                    >
                                        <Icon name="folder-simple" size={14} />
                                        <span className="flex-1 min-w-0 truncate">{project.name}</span>
                                        {current && <Icon name="check" size={14} />}
                                    </button>
                                );
                            })}
                        </div>
                    )}
                    <div className="border-t border-rule -mx-1.5 my-0.5" />
                    {[
                        { id: "new", icon: "plus", label: t("newProject"), run: work.onNewProject },
                        { id: "files", icon: "folder-open", label: t("showProjectFiles"), run: work.onShow },
                    ]
                        .filter((item) => item.run)
                        .map((item) => (
                            <button
                                key={item.id}
                                type="button"
                                onClick={() => {
                                    close();
                                    item.run!();
                                }}
                                className="w-full flex items-center gap-2 px-2 py-1 rounded-xs text-start text-[0.75rem] text-text-secondary hover:text-text-primary hover:bg-surface-raised"
                            >
                                <Icon name={item.icon as never} size={13} />
                                {item.label}
                            </button>
                        ))}
                </>
            )}
        </Popover>
    );
}
