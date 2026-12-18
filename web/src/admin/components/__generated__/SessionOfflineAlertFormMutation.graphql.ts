/**
 * @generated SignedSource<<0b310bc8702a6a4c49b89535b1235a1d>>
 * @lightSyntaxTransform
 */

/* tslint:disable */
/* eslint-disable */
// @ts-nocheck

import { ConcreteRequest } from 'relay-runtime';
import { FragmentRefs } from "relay-runtime";
export type SessionOfflineAlertFormMutation$variables = {
  afterSeconds?: number | null | undefined;
  enabled: boolean;
  id: string;
  userIds: ReadonlyArray<string>;
};
export type SessionOfflineAlertFormMutation$data = {
  readonly updateSessionOfflineAlert: {
    readonly " $fragmentSpreads": FragmentRefs<"SessionOfflineAlertForm_session">;
  };
};
export type SessionOfflineAlertFormMutation = {
  response: SessionOfflineAlertFormMutation$data;
  variables: SessionOfflineAlertFormMutation$variables;
};

const node: ConcreteRequest = (function(){
var v0 = {
  "defaultValue": null,
  "kind": "LocalArgument",
  "name": "afterSeconds"
},
v1 = {
  "defaultValue": null,
  "kind": "LocalArgument",
  "name": "enabled"
},
v2 = {
  "defaultValue": null,
  "kind": "LocalArgument",
  "name": "id"
},
v3 = {
  "defaultValue": null,
  "kind": "LocalArgument",
  "name": "userIds"
},
v4 = [
  {
    "kind": "Variable",
    "name": "afterSeconds",
    "variableName": "afterSeconds"
  },
  {
    "kind": "Variable",
    "name": "enabled",
    "variableName": "enabled"
  },
  {
    "kind": "Variable",
    "name": "id",
    "variableName": "id"
  },
  {
    "kind": "Variable",
    "name": "userIds",
    "variableName": "userIds"
  }
],
v5 = {
  "alias": null,
  "args": null,
  "kind": "ScalarField",
  "name": "id",
  "storageKey": null
},
v6 = {
  "alias": null,
  "args": null,
  "kind": "ScalarField",
  "name": "email",
  "storageKey": null
};
return {
  "fragment": {
    "argumentDefinitions": [
      (v0/*:: as any*/),
      (v1/*:: as any*/),
      (v2/*:: as any*/),
      (v3/*:: as any*/)
    ],
    "kind": "Fragment",
    "metadata": null,
    "name": "SessionOfflineAlertFormMutation",
    "selections": [
      {
        "alias": null,
        "args": (v4/*:: as any*/),
        "concreteType": "Session",
        "kind": "LinkedField",
        "name": "updateSessionOfflineAlert",
        "plural": false,
        "selections": [
          {
            "args": null,
            "kind": "FragmentSpread",
            "name": "SessionOfflineAlertForm_session"
          }
        ],
        "storageKey": null
      }
    ],
    "type": "MutationRoot",
    "abstractKey": null
  },
  "kind": "Request",
  "operation": {
    "argumentDefinitions": [
      (v2/*:: as any*/),
      (v1/*:: as any*/),
      (v0/*:: as any*/),
      (v3/*:: as any*/)
    ],
    "kind": "Operation",
    "name": "SessionOfflineAlertFormMutation",
    "selections": [
      {
        "alias": null,
        "args": (v4/*:: as any*/),
        "concreteType": "Session",
        "kind": "LinkedField",
        "name": "updateSessionOfflineAlert",
        "plural": false,
        "selections": [
          (v5/*:: as any*/),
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
                  (v6/*:: as any*/),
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
                  (v5/*:: as any*/),
                  (v6/*:: as any*/),
                  {
                    "alias": null,
                    "args": null,
                    "kind": "ScalarField",
                    "name": "role",
                    "storageKey": null
                  }
                ],
                "storageKey": null
              },
              (v5/*:: as any*/)
            ],
            "storageKey": null
          }
        ],
        "storageKey": null
      }
    ]
  },
  "params": {
    "cacheID": "3c91f0a9b6da11739539786d82590643",
    "id": null,
    "metadata": {},
    "name": "SessionOfflineAlertFormMutation",
    "operationKind": "mutation",
    "text": "mutation SessionOfflineAlertFormMutation(\n  $id: ID!\n  $enabled: Boolean!\n  $afterSeconds: Int\n  $userIds: [ID!]!\n) {\n  updateSessionOfflineAlert(id: $id, enabled: $enabled, afterSeconds: $afterSeconds, userIds: $userIds) {\n    ...SessionOfflineAlertForm_session\n    id\n  }\n}\n\nfragment SessionOfflineAlertForm_session on Session {\n  id\n  offlineAlert {\n    enabled\n    afterSeconds\n    effectiveAfterSeconds\n    thresholdOptions\n    recipients {\n      userId\n      email\n      qualifies\n    }\n  }\n  location {\n    usersWithAccess {\n      id\n      email\n      role\n    }\n    id\n  }\n}\n"
  }
};
})();

(node as any).hash = "ae631ea9dbab74eafa946b2f556ec3cd";

export default node;
