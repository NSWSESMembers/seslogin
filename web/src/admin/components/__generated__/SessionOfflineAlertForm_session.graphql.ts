/**
 * @generated SignedSource<<f73debf52f2d2406efe7091dc5e0ab0c>>
 * @lightSyntaxTransform
 */

/* tslint:disable */
/* eslint-disable */
// @ts-nocheck

import { ReaderFragment } from 'relay-runtime';
export type LocationUserRole = "ADMIN" | "READ_ONLY" | "%future added value";
import { FragmentRefs } from "relay-runtime";
export type SessionOfflineAlertForm_session$data = {
  readonly id: string;
  readonly location: {
    readonly usersWithAccess: ReadonlyArray<{
      readonly email: string;
      readonly id: string;
      readonly role: LocationUserRole;
    }>;
  };
  readonly offlineAlert: {
    readonly afterSeconds: number | null | undefined;
    readonly effectiveAfterSeconds: number;
    readonly enabled: boolean;
    readonly recipients: ReadonlyArray<{
      readonly email: string | null | undefined;
      readonly qualifies: boolean;
      readonly userId: string;
    }>;
    readonly thresholdOptions: ReadonlyArray<number>;
  } | null | undefined;
  readonly " $fragmentType": "SessionOfflineAlertForm_session";
};
export type SessionOfflineAlertForm_session$key = {
  readonly " $data"?: SessionOfflineAlertForm_session$data;
  readonly " $fragmentSpreads": FragmentRefs<"SessionOfflineAlertForm_session">;
};

const node: ReaderFragment = (function(){
var v0 = {
  "alias": null,
  "args": null,
  "kind": "ScalarField",
  "name": "id",
  "storageKey": null
},
v1 = {
  "alias": null,
  "args": null,
  "kind": "ScalarField",
  "name": "email",
  "storageKey": null
};
return {
  "argumentDefinitions": [],
  "kind": "Fragment",
  "metadata": null,
  "name": "SessionOfflineAlertForm_session",
  "selections": [
    (v0/*:: as any*/),
    {
      "alias": null,
      "args": null,
      "concreteType": "SessionOfflineAlert",
      "kind": "LinkedField",
      "name": "offlineAlert",
      "plural": false,
      "selections": [
        {
          "alias": null,
          "args": null,
          "kind": "ScalarField",
          "name": "enabled",
          "storageKey": null
        },
        {
          "alias": null,
          "args": null,
          "kind": "ScalarField",
          "name": "afterSeconds",
          "storageKey": null
        },
        {
          "alias": null,
          "args": null,
          "kind": "ScalarField",
          "name": "effectiveAfterSeconds",
          "storageKey": null
        },
        {
          "alias": null,
          "args": null,
          "kind": "ScalarField",
          "name": "thresholdOptions",
          "storageKey": null
        },
        {
          "alias": null,
          "args": null,
          "concreteType": "OfflineAlertRecipient",
          "kind": "LinkedField",
          "name": "recipients",
          "plural": true,
          "selections": [
            {
              "alias": null,
              "args": null,
              "kind": "ScalarField",
              "name": "userId",
              "storageKey": null
            },
            (v1/*:: as any*/),
            {
              "alias": null,
              "args": null,
              "kind": "ScalarField",
              "name": "qualifies",
              "storageKey": null
            }
          ],
          "storageKey": null
        }
      ],
      "storageKey": null
    },
    {
      "alias": null,
      "args": null,
      "concreteType": "Location",
      "kind": "LinkedField",
      "name": "location",
      "plural": false,
      "selections": [
        {
          "alias": null,
          "args": null,
          "concreteType": "LocationUser",
          "kind": "LinkedField",
          "name": "usersWithAccess",
          "plural": true,
          "selections": [
            (v0/*:: as any*/),
            (v1/*:: as any*/),
            {
              "alias": null,
              "args": null,
              "kind": "ScalarField",
              "name": "role",
              "storageKey": null
            }
          ],
          "storageKey": null
        }
      ],
      "storageKey": null
    }
  ],
  "type": "Session",
  "abstractKey": null
};
})();

(node as any).hash = "4d005b1ef526d103fda35049baeb84b5";

export default node;
