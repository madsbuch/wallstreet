import { useAppData } from "../../lib/appData";
import { StatementsSettings } from "../../screens/Settings";

export default function StatementsSection() {
  const { status, refresh } = useAppData();
  return <StatementsSettings status={status} onChanged={() => void refresh()} />;
}
