import { useNarrow } from "../../lib/appData";
import { Navigate } from "../../router";

/** On a wide window the settings open on their first section; on a narrow one, on the list. */
// Spec: dial.SEC-8, dial.SEC-7
export default function SettingsIndex() {
  const narrow = useNarrow();
  return narrow ? null : <Navigate to="/settings/statements" replace />;
}
