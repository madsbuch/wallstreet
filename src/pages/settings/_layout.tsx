import { useEffect } from "react";
import { Outlet, useLocation, useNavigate as useRawNavigate } from "react-router";
import { Icon, ICONS } from "../../components/Icon";
import { useAppData, useNarrow } from "../../lib/appData";
import { Link } from "../../router";
import { AboutApp, SECTIONS } from "../../screens/Settings";

/** The settings: a place of the app, its sections one level deep, each at its own address. */
// Spec: dial.ENT-7, dial.ENT-8, dial.SEC-2, dial.SEC-3, dial.SEC-6, dial.SEC-7, dial.CHG-7
export default function SettingsLayout() {
  const { status, returnTo } = useAppData();
  const location = useLocation();
  const navigate = useRawNavigate();
  const narrow = useNarrow();
  const atList = location.pathname === "/settings" || location.pathname === "/settings/";
  const section = SECTIONS.find((s) => location.pathname === s.to);
  const close = () => navigate(returnTo);

  // Escape leaves the settings, unless it is closing something in a field.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target;
      const inField = t instanceof HTMLInputElement || t instanceof HTMLSelectElement || t instanceof HTMLTextAreaElement;
      if (e.key === "Escape" && !inField) navigate(returnTo);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [navigate, returnTo]);

  const showList = !narrow || atList;
  const showSection = !narrow || !atList;

  return (
    <div className="settings">
      <div className="settings-head">
        {narrow && !atList ? (
          <Link to="/settings" className="icon-btn" aria-label="All settings">
            <Icon d={ICONS.back} />
          </Link>
        ) : null}
        <h1>{narrow && section ? section.label : "Settings"}</h1>
        <button className="icon-btn settings-close" onClick={close} aria-label="Close the settings" title="Close (Esc)">
          <Icon d={ICONS.close} />
        </button>
      </div>
      <div className={narrow ? "settings-body" : "settings-body wide"}>
        {showList && (
          <nav className="settings-list" aria-label="Sections">
            {SECTIONS.map((s) => (
              <Link
                key={s.to}
                to={s.to}
                className={location.pathname === s.to ? "settings-link active" : "settings-link"}
                aria-current={location.pathname === s.to ? "page" : undefined}
              >
                <span className="settings-link-label">{s.label}</span>
                <span className="small muted">{s.about}</span>
              </Link>
            ))}
            <AboutApp status={status} />
          </nav>
        )}
        {showSection && (
          <div className="settings-open">
            <Outlet />
          </div>
        )}
      </div>
    </div>
  );
}
