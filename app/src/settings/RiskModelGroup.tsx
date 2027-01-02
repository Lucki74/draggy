import { removeRiskModel, useRiskModel, useSmartState } from "../app/riskModel";
import { fill } from "../onboarding/text";
import { Icon } from "../ui/icons/Icon";
import { Button, Group, Row } from "./Controls";

/** The risk model behind Smart mode: whether it is here, and the way to remove it. */
export default function RiskModelGroup({ t }: { t: (key: string) => string }) {
  const { status, percent, failure } = useRiskModel();
  const smart = useSmartState();
  // Where Smart has no use for the model there is nothing to say, unless one is still here to remove.
  if (!status?.supported || (smart === "off" && !status.installed)) return null;

  const description =
    percent !== null
      ? fill(t("riskModelInstalling"), { percent: String(percent) })
      : failure !== null
        ? `${status.installed ? "" : t("riskModelFailed")} ${failure}`.trim()
        : t(status.installed ? "riskModelHint" : "riskModelMissing");

  return (
    <Group title={t("riskModel")}>
      <Row label={t("riskModel")} description={description}>
        {status.installed && percent === null && (
          <Button onClick={() => void removeRiskModel()}>
            <Icon name="trash" size={16} />
            {t("riskModelRemove")}
          </Button>
        )}
      </Row>
    </Group>
  );
}
