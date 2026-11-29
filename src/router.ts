// Generouted, changes to this file will be overridden
/* eslint-disable */

import { components, hooks, utils } from '@generouted/react-router/client'

export type Path =
  | `/`
  | `/data`
  | `/holdings`
  | `/holdings/:isin`
  | `/ledger`
  | `/overview`
  | `/settings`
  | `/settings/analyst`
  | `/settings/diagnostics`
  | `/settings/statements`
  | `/settings/sync`

export type Params = {
  '/holdings/:isin': { isin: string }
}

export type ModalPath = never

export const { Link, Navigate } = components<Path, Params>()
export const { useModals, useNavigate, useParams } = hooks<Path, Params, ModalPath>()
export const { redirect } = utils<Path, Params>()
