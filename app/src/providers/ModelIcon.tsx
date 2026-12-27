import Logo from "../Logo";
import { ProviderIcon } from "./ProviderIcon";
import { modelLogo } from "./modelLogo";

/** A model's logo, else its provider's. The local engine has no type, or "draggy", and shows the dragon. */
export function ModelIcon({ model, type, name, size = "w-4 h-4" }: { model: string; type?: string; name: string; size?: string }) {
  const logo = modelLogo(model) ?? type;
  if (!logo || logo === "draggy") return <Logo className={`${size} flex-shrink-0 text-text-primary`} />;
  return <ProviderIcon type={logo} name={name} size={size} />;
}
