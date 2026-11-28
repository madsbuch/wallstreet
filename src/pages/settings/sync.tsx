import { useAppData } from "../../lib/appData";
import { SyncSettings } from "../../screens/Sync";

export default function SyncSection() {
  const { refresh } = useAppData();
  return <SyncSettings onChanged={() => void refresh()} />;
}
