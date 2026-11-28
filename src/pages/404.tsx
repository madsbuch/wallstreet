import { Navigate } from "../router";

/** An address that leads nowhere opens the overview. */
export default function NotFound() {
  return <Navigate to="/overview" replace />;
}
