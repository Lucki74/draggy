import { IconButton } from "../ui/IconButton";
import { Menu, type MenuEntry } from "../ui/Menu";
import { isFiltering, type SessionFilter, type SmartFolder } from "./sessionView";

interface Option {
  value: string;
  label: string;
}

interface Props {
  filter: SessionFilter;
  folders: SmartFolder[];
  tags: Option[];
  models: Option[];
  /** Empty for chats, which sit in no project. */
  projects: Option[];
  onFilter: (next: SessionFilter) => void;
  onSaveFolder: () => void;
  onRemoveFolder: (id: string) => void;
  t: (key: string) => string;
}

/** The sidebar's filter button: tags, models, projects and the filters saved as smart folders. */
export function SessionFilterMenu({ filter, folders, tags, models, projects, onFilter, onSaveFolder, onRemoveFolder, t }: Props) {
  const section = (key: keyof SessionFilter, heading: string, options: Option[]): MenuEntry[] =>
    options.length
      ? [
          { type: "heading", id: `${key}-heading`, label: heading },
          ...options.map((option) => ({
            id: `${key}:${option.value}`,
            label: option.label,
            checked: filter[key] === option.value,
            // Choosing the checked one again takes it off.
            onSelect: () => onFilter({ ...filter, [key]: filter[key] === option.value ? undefined : option.value }),
          })),
        ]
      : [];

  const items: MenuEntry[] = [
    ...(isFiltering(filter)
      ? [
          { id: "clear", label: t("filterClear"), onSelect: () => onFilter({}) },
          { id: "save", label: t("smartFolderSave"), onSelect: onSaveFolder },
        ]
      : []),
    ...(folders.length
      ? [
          { type: "heading" as const, id: "folders-heading", label: t("smartFolders") },
          ...folders.map((folder) => ({
            id: folder.id,
            label: folder.name,
            onSelect: () => onFilter(folder.filter),
            hoverActions: [{ id: "remove", label: t("smartFolderDelete"), onSelect: () => onRemoveFolder(folder.id) }],
          })),
        ]
      : []),
    ...section("tag", t("sessionTags"), tags),
    ...section("model", t("models"), models),
    ...section("project", t("projects"), projects),
  ];

  if (!items.length) return null;
  return (
    <Menu
      label={t("filterSessions")}
      items={items}
      fitWindow
      trigger={(props) => <IconButton {...props} name="funnel" label={t("filterSessions")} size="sm" />}
    />
  );
}
