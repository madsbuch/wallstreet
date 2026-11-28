import { useAppData } from "../../lib/appData";
import { AnalystSettings } from "../../screens/Settings";

export default function AnalystSection() {
  const { status, refresh } = useAppData();
  return <AnalystSettings status={status} onChanged={() => void refresh()} />;
}
