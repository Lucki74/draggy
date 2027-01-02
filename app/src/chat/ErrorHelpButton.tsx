import { useContext } from "react";
import { Button, type ButtonVariant } from "../ui/Button";
import { swallowed } from "../logger";
import { ErrorHelpContext, errorHelp, failedProvider, type ErrorHelp } from "./errorHelp";

const LABELS: Record<ErrorHelp, string> = {
  provider: "errorOpenProvider",
  signIn: "errorSignInAgain",
  pickModel: "errorPickModel",
  models: "openModels",
  hooks: "errorOpenHooks",
};

/** The way to the place a failure's text names. Draws nothing when it names none, or this screen cannot go there. */
export default function ErrorHelpButton({ text, variant = "secondary", t }: { text: string; variant?: ButtonVariant; t: (key: string) => string }) {
  const actions = useContext(ErrorHelpContext);
  const help = errorHelp(text);
  if (!actions || !help || (help === "pickModel" && !actions.pickModel)) return null;

  const go = async () => {
    if (help === "pickModel") return actions.pickModel?.();
    if (help === "models" || help === "hooks") return actions.openSettings(help);
    const instances = await window.draggy?.providers?.list().catch(swallowed("providers", "the page opens without a provider picked", []));
    const provider = failedProvider(text, actions.model, instances ?? []);
    actions.openSettings("providers", provider ? { provider } : undefined);
  };

  return (
    <Button variant={variant} size="dense" onClick={() => void go()}>
      {t(LABELS[help])}
    </Button>
  );
}
