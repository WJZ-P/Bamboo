import { t } from "../i18n";
import { Button, Overlays, Window } from "../ui";

/** 部件样张：每个部件的每种样子。 / Every part in every state. */
export function Gallery() {
  return (
    <main>
      <Window title={t("部件样张", "Parts")}>
        <Button>{t("石头", "Stone")}</Button>
      </Window>
      <Overlays />
    </main>
  );
}
