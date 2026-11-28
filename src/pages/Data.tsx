import { useAppData } from "../lib/appData";
import { Data } from "../screens/Data";

export default function DataPlace() {
  const { status, report, refresh } = useAppData();
  return <Data status={status} report={report} onChanged={refresh} />;
}
