import type { IconName } from "../ui/icons/Icon";

type Translate = (key: string) => string;

export const CAPABILITIES: { id: string; icon: IconName; label: string }[] = [
  { id: "tools", icon: "gear-six", label: "capabilityTools" },
  { id: "vision", icon: "eye", label: "capabilityVision" },
  { id: "thinking", icon: "brain", label: "capabilityThinking" },
  { id: "image-generation", icon: "image", label: "capabilityImageGeneration" },
  { id: "embedding", icon: "database", label: "capabilityEmbedding" },
];

/** What a model can do, in words. */
export const abilitiesOf = (capabilities: string[] | undefined, t: Translate) =>
  CAPABILITIES.filter((capability) => capabilities?.includes(capability.id)).map((capability) => t(capability.label)).join(", ");
