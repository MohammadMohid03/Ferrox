/**
 * Program IDL in camelCase format in order to be used in JS/TS.
 *
 * Note that this is only a type helper and is not the actual IDL. The original
 * IDL can be found at `target/idl/ferrox_clob.json`.
 */
export type FerroxClob = {
  "address": "859smdS7G9dyi9vPuwBVJTZQnAij4tB5cPZko9RabHu5",
  "metadata": {
    "name": "ferroxClob",
    "version": "0.1.0",
    "spec": "0.1.0",
    "description": "Ferrox on-chain central limit order book (Anchor).",
    "repository": "https://github.com/ferrox-dex/ferrox"
  },
  "instructions": [
    {
      "name": "cancelAll",
      "docs": [
        "Cancels up to `limit` resting orders."
      ],
      "discriminator": [
        98,
        191,
        75,
        220,
        115,
        40,
        71,
        237
      ],
      "accounts": [
        {
          "name": "owner",
          "signer": true,
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "market",
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "openOrders",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  111,
                  112,
                  101,
                  110,
                  95,
                  111,
                  114,
                  100,
                  101,
                  114,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              },
              {
                "kind": "account",
                "path": "owner"
              }
            ]
          }
        },
        {
          "name": "bids",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "asks",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "eventAuthority"
        },
        {
          "name": "program"
        }
      ],
      "args": [
        {
          "name": "limit",
          "type": "u8"
        }
      ]
    },
    {
      "name": "cancelOrder",
      "docs": [
        "Cancels a resting order by order id."
      ],
      "discriminator": [
        95,
        129,
        237,
        240,
        8,
        49,
        223,
        132
      ],
      "accounts": [
        {
          "name": "owner",
          "signer": true,
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "market",
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "openOrders",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  111,
                  112,
                  101,
                  110,
                  95,
                  111,
                  114,
                  100,
                  101,
                  114,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              },
              {
                "kind": "account",
                "path": "owner"
              }
            ]
          }
        },
        {
          "name": "bids",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "asks",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "eventAuthority"
        },
        {
          "name": "program"
        }
      ],
      "args": [
        {
          "name": "orderId",
          "type": "u128"
        }
      ]
    },
    {
      "name": "cancelOrderByClientId",
      "docs": [
        "Cancels a resting order by client order id."
      ],
      "discriminator": [
        223,
        248,
        134,
        155,
        106,
        111,
        152,
        171
      ],
      "accounts": [
        {
          "name": "owner",
          "signer": true,
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "market",
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "openOrders",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  111,
                  112,
                  101,
                  110,
                  95,
                  111,
                  114,
                  100,
                  101,
                  114,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              },
              {
                "kind": "account",
                "path": "owner"
              }
            ]
          }
        },
        {
          "name": "bids",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "asks",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "eventAuthority"
        },
        {
          "name": "program"
        }
      ],
      "args": [
        {
          "name": "clientOrderId",
          "type": "u64"
        }
      ]
    },
    {
      "name": "collectFees",
      "docs": [
        "Authority only: transfers accrued fees out of the quote vault."
      ],
      "discriminator": [
        164,
        152,
        207,
        99,
        30,
        186,
        19,
        182
      ],
      "accounts": [
        {
          "name": "authority",
          "signer": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "marketAuthority",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  109,
                  97,
                  114,
                  107,
                  101,
                  116,
                  95,
                  97,
                  117,
                  116,
                  104,
                  111,
                  114,
                  105,
                  116,
                  121
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "quoteMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "quoteVault",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "destination",
          "writable": true
        },
        {
          "name": "quoteTokenProgram"
        }
      ],
      "args": []
    },
    {
      "name": "consumeEvents",
      "docs": [
        "Permissionless crank: applies up to `limit` queued events."
      ],
      "discriminator": [
        221,
        145,
        177,
        52,
        31,
        47,
        63,
        201
      ],
      "accounts": [
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "eventQueue",
          "writable": true,
          "relations": [
            "market"
          ]
        }
      ],
      "args": [
        {
          "name": "limit",
          "type": "u16"
        }
      ]
    },
    {
      "name": "createOpenOrders",
      "docs": [
        "Creates the caller's open-orders account for a market."
      ],
      "discriminator": [
        229,
        194,
        212,
        172,
        8,
        10,
        134,
        147
      ],
      "accounts": [
        {
          "name": "payer",
          "writable": true,
          "signer": true
        },
        {
          "name": "owner",
          "docs": [
            "Wallet that will control the account."
          ],
          "signer": true
        },
        {
          "name": "market"
        },
        {
          "name": "openOrders",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  111,
                  112,
                  101,
                  110,
                  95,
                  111,
                  114,
                  100,
                  101,
                  114,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              },
              {
                "kind": "account",
                "path": "owner"
              }
            ]
          }
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": []
    },
    {
      "name": "deposit",
      "docs": [
        "Moves tokens from the owner into the market's vaults."
      ],
      "discriminator": [
        242,
        35,
        198,
        137,
        82,
        225,
        242,
        182
      ],
      "accounts": [
        {
          "name": "owner",
          "signer": true,
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "tokens",
          "accounts": [
            {
              "name": "market"
            },
            {
              "name": "marketAuthority",
              "pda": {
                "seeds": [
                  {
                    "kind": "const",
                    "value": [
                      109,
                      97,
                      114,
                      107,
                      101,
                      116,
                      95,
                      97,
                      117,
                      116,
                      104,
                      111,
                      114,
                      105,
                      116,
                      121
                    ]
                  },
                  {
                    "kind": "account",
                    "path": "market"
                  }
                ]
              }
            },
            {
              "name": "baseMint",
              "relations": [
                "market"
              ]
            },
            {
              "name": "quoteMint",
              "relations": [
                "market"
              ]
            },
            {
              "name": "baseVault",
              "writable": true,
              "relations": [
                "market"
              ]
            },
            {
              "name": "quoteVault",
              "writable": true,
              "relations": [
                "market"
              ]
            },
            {
              "name": "baseTokenProgram"
            },
            {
              "name": "quoteTokenProgram"
            }
          ]
        },
        {
          "name": "openOrders",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  111,
                  112,
                  101,
                  110,
                  95,
                  111,
                  114,
                  100,
                  101,
                  114,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "tokens.market",
                "account": "marketTokens"
              },
              {
                "kind": "account",
                "path": "owner"
              }
            ]
          }
        },
        {
          "name": "userBase",
          "writable": true
        },
        {
          "name": "userQuote",
          "writable": true
        }
      ],
      "args": [
        {
          "name": "baseAmount",
          "type": "u64"
        },
        {
          "name": "quoteAmount",
          "type": "u64"
        }
      ]
    },
    {
      "name": "initializeMarket",
      "docs": [
        "Creates a market, its vaults, and initialises the pre-allocated book",
        "sides and event queue."
      ],
      "discriminator": [
        35,
        35,
        189,
        193,
        155,
        48,
        170,
        203
      ],
      "accounts": [
        {
          "name": "payer",
          "docs": [
            "Pays rent for the market and vaults."
          ],
          "writable": true,
          "signer": true
        },
        {
          "name": "authority",
          "docs": [
            "Market admin; signs so nobody can create markets in its name."
          ],
          "signer": true
        },
        {
          "name": "market",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  109,
                  97,
                  114,
                  107,
                  101,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "baseMint"
              },
              {
                "kind": "account",
                "path": "quoteMint"
              },
              {
                "kind": "account",
                "path": "authority"
              }
            ]
          }
        },
        {
          "name": "marketAuthority",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  109,
                  97,
                  114,
                  107,
                  101,
                  116,
                  95,
                  97,
                  117,
                  116,
                  104,
                  111,
                  114,
                  105,
                  116,
                  121
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "bids",
          "docs": [
            "Pre-allocated by the client, owned by this program, all zeros."
          ],
          "writable": true
        },
        {
          "name": "asks",
          "docs": [
            "Pre-allocated by the client, owned by this program, all zeros."
          ],
          "writable": true
        },
        {
          "name": "eventQueue",
          "docs": [
            "Pre-allocated by the client, owned by this program, all zeros."
          ],
          "writable": true
        },
        {
          "name": "baseMint"
        },
        {
          "name": "quoteMint"
        },
        {
          "name": "baseVault",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  98,
                  97,
                  115,
                  101,
                  95,
                  118,
                  97,
                  117,
                  108,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "quoteVault",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  113,
                  117,
                  111,
                  116,
                  101,
                  95,
                  118,
                  97,
                  117,
                  108,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "baseTokenProgram"
        },
        {
          "name": "quoteTokenProgram"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        },
        {
          "name": "eventAuthority"
        },
        {
          "name": "program"
        }
      ],
      "args": [
        {
          "name": "args",
          "type": {
            "defined": {
              "name": "initializeMarketArgs"
            }
          }
        }
      ]
    },
    {
      "name": "placeOrder",
      "docs": [
        "Places a limit, post-only, IOC or FOK order."
      ],
      "discriminator": [
        51,
        194,
        155,
        175,
        109,
        130,
        96,
        106
      ],
      "accounts": [
        {
          "name": "owner",
          "signer": true,
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "market",
          "writable": true,
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "openOrders",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  111,
                  112,
                  101,
                  110,
                  95,
                  111,
                  114,
                  100,
                  101,
                  114,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              },
              {
                "kind": "account",
                "path": "owner"
              }
            ]
          }
        },
        {
          "name": "bids",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "asks",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "eventQueue",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "eventAuthority"
        },
        {
          "name": "program"
        }
      ],
      "args": [
        {
          "name": "args",
          "type": {
            "defined": {
              "name": "placeOrderArgs"
            }
          }
        }
      ]
    },
    {
      "name": "settleFunds",
      "docs": [
        "Permissionless: sends all free balances to the owner's token accounts."
      ],
      "discriminator": [
        238,
        64,
        163,
        96,
        75,
        171,
        16,
        33
      ],
      "accounts": [
        {
          "name": "tokens",
          "accounts": [
            {
              "name": "market"
            },
            {
              "name": "marketAuthority",
              "pda": {
                "seeds": [
                  {
                    "kind": "const",
                    "value": [
                      109,
                      97,
                      114,
                      107,
                      101,
                      116,
                      95,
                      97,
                      117,
                      116,
                      104,
                      111,
                      114,
                      105,
                      116,
                      121
                    ]
                  },
                  {
                    "kind": "account",
                    "path": "market"
                  }
                ]
              }
            },
            {
              "name": "baseMint",
              "relations": [
                "market"
              ]
            },
            {
              "name": "quoteMint",
              "relations": [
                "market"
              ]
            },
            {
              "name": "baseVault",
              "writable": true,
              "relations": [
                "market"
              ]
            },
            {
              "name": "quoteVault",
              "writable": true,
              "relations": [
                "market"
              ]
            },
            {
              "name": "baseTokenProgram"
            },
            {
              "name": "quoteTokenProgram"
            }
          ]
        },
        {
          "name": "owner",
          "docs": [
            "token accounts' authority."
          ],
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "openOrders",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  111,
                  112,
                  101,
                  110,
                  95,
                  111,
                  114,
                  100,
                  101,
                  114,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "tokens.market",
                "account": "marketTokens"
              },
              {
                "kind": "account",
                "path": "owner"
              }
            ]
          }
        },
        {
          "name": "ownerBase",
          "writable": true
        },
        {
          "name": "ownerQuote",
          "writable": true
        }
      ],
      "args": []
    },
    {
      "name": "withdraw",
      "docs": [
        "Moves free balance out to any token accounts the owner chooses."
      ],
      "discriminator": [
        183,
        18,
        70,
        156,
        148,
        109,
        161,
        34
      ],
      "accounts": [
        {
          "name": "owner",
          "signer": true,
          "relations": [
            "openOrders"
          ]
        },
        {
          "name": "tokens",
          "accounts": [
            {
              "name": "market"
            },
            {
              "name": "marketAuthority",
              "pda": {
                "seeds": [
                  {
                    "kind": "const",
                    "value": [
                      109,
                      97,
                      114,
                      107,
                      101,
                      116,
                      95,
                      97,
                      117,
                      116,
                      104,
                      111,
                      114,
                      105,
                      116,
                      121
                    ]
                  },
                  {
                    "kind": "account",
                    "path": "market"
                  }
                ]
              }
            },
            {
              "name": "baseMint",
              "relations": [
                "market"
              ]
            },
            {
              "name": "quoteMint",
              "relations": [
                "market"
              ]
            },
            {
              "name": "baseVault",
              "writable": true,
              "relations": [
                "market"
              ]
            },
            {
              "name": "quoteVault",
              "writable": true,
              "relations": [
                "market"
              ]
            },
            {
              "name": "baseTokenProgram"
            },
            {
              "name": "quoteTokenProgram"
            }
          ]
        },
        {
          "name": "openOrders",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  111,
                  112,
                  101,
                  110,
                  95,
                  111,
                  114,
                  100,
                  101,
                  114,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "tokens.market",
                "account": "marketTokens"
              },
              {
                "kind": "account",
                "path": "owner"
              }
            ]
          }
        },
        {
          "name": "destinationBase",
          "docs": [
            "Any base token account; the owner chooses where funds go."
          ],
          "writable": true
        },
        {
          "name": "destinationQuote",
          "docs": [
            "Any quote token account; the owner chooses where funds go."
          ],
          "writable": true
        }
      ],
      "args": [
        {
          "name": "baseAmount",
          "type": "u64"
        },
        {
          "name": "quoteAmount",
          "type": "u64"
        }
      ]
    }
  ],
  "accounts": [
    {
      "name": "bookSide",
      "discriminator": [
        72,
        44,
        225,
        141,
        178,
        130,
        97,
        57
      ]
    },
    {
      "name": "eventQueueAccount",
      "discriminator": [
        93,
        20,
        178,
        103,
        91,
        97,
        89,
        162
      ]
    },
    {
      "name": "market",
      "discriminator": [
        219,
        190,
        213,
        55,
        0,
        227,
        198,
        154
      ]
    },
    {
      "name": "openOrders",
      "discriminator": [
        139,
        166,
        123,
        206,
        111,
        2,
        116,
        33
      ]
    }
  ],
  "events": [
    {
      "name": "eventsConsumed",
      "discriminator": [
        215,
        189,
        44,
        221,
        117,
        199,
        17,
        252
      ]
    },
    {
      "name": "feesCollected",
      "discriminator": [
        233,
        23,
        117,
        225,
        107,
        178,
        254,
        8
      ]
    },
    {
      "name": "fundsMoved",
      "discriminator": [
        45,
        213,
        142,
        27,
        233,
        76,
        210,
        8
      ]
    },
    {
      "name": "marketInitialized",
      "discriminator": [
        134,
        160,
        122,
        87,
        50,
        3,
        255,
        81
      ]
    },
    {
      "name": "orderPlaced",
      "discriminator": [
        96,
        130,
        204,
        234,
        169,
        219,
        216,
        227
      ]
    },
    {
      "name": "ordersCancelled",
      "discriminator": [
        7,
        134,
        210,
        3,
        65,
        222,
        254,
        188
      ]
    }
  ],
  "errors": [
    {
      "code": 6000,
      "name": "overflow",
      "msg": "Arithmetic overflow"
    },
    {
      "code": 6001,
      "name": "invalidPrice",
      "msg": "Price must be greater than zero"
    },
    {
      "code": 6002,
      "name": "invalidQuantity",
      "msg": "Quantity must be greater than zero"
    },
    {
      "code": 6003,
      "name": "invalidMarketParams",
      "msg": "Invalid market parameters (lot/tick size or fees)"
    },
    {
      "code": 6004,
      "name": "invalidMatchLimit",
      "msg": "max_fills must be between 1 and the program limit"
    },
    {
      "code": 6005,
      "name": "invalidEnumValue",
      "msg": "Invalid enum value in account data"
    },
    {
      "code": 6006,
      "name": "bookFull",
      "msg": "Order book side is full and the order is not better than the worst resting order"
    },
    {
      "code": 6007,
      "name": "eventQueueFull",
      "msg": "Event queue is full; crank consume_events first"
    },
    {
      "code": 6008,
      "name": "eventQueueEmpty",
      "msg": "Event queue is empty"
    },
    {
      "code": 6009,
      "name": "duplicateOrderId",
      "msg": "Duplicate order id"
    },
    {
      "code": 6010,
      "name": "orderNotFound",
      "msg": "Order not found on the book (filled, cancelled, or awaiting the crank)"
    },
    {
      "code": 6011,
      "name": "tooManyOpenOrders",
      "msg": "Too many open orders for this account"
    },
    {
      "code": 6012,
      "name": "insufficientFunds",
      "msg": "Insufficient free balance in the open-orders account"
    },
    {
      "code": 6013,
      "name": "postOnlyWouldCross",
      "msg": "Post-only order would cross the book"
    },
    {
      "code": 6014,
      "name": "fillOrKillNotFilled",
      "msg": "Fill-or-kill order could not be completely filled"
    },
    {
      "code": 6015,
      "name": "selfTrade",
      "msg": "Order would trade against the owner's own resting order"
    },
    {
      "code": 6016,
      "name": "invariantViolation",
      "msg": "Internal invariant violated"
    },
    {
      "code": 6017,
      "name": "sameMint",
      "msg": "Base and quote mints must differ"
    },
    {
      "code": 6018,
      "name": "duplicateBookAccount",
      "msg": "Bids, asks and event queue must be distinct accounts"
    },
    {
      "code": 6019,
      "name": "invalidAccountSize",
      "msg": "Account has the wrong size"
    },
    {
      "code": 6020,
      "name": "unsupportedMintExtension",
      "msg": "Mint uses a Token-2022 extension that is not supported"
    },
    {
      "code": 6021,
      "name": "zeroAmount",
      "msg": "Amount must be greater than zero"
    },
    {
      "code": 6022,
      "name": "missingOpenOrdersAccount",
      "msg": "Open-orders account for the next event was not supplied"
    },
    {
      "code": 6023,
      "name": "wrongMarket",
      "msg": "Open-orders account belongs to a different market"
    },
    {
      "code": 6024,
      "name": "accountNotWritable",
      "msg": "Remaining account must be writable"
    },
    {
      "code": 6025,
      "name": "noFeesToCollect",
      "msg": "No fees to collect"
    },
    {
      "code": 6026,
      "name": "invalidTimestamp",
      "msg": "Clock returned a negative timestamp"
    }
  ],
  "types": [
    {
      "name": "anyEvent",
      "docs": [
        "Queue event. kind: 1 fill, 2 out; data is kind-specific."
      ],
      "serialization": "bytemuck",
      "repr": {
        "kind": "c"
      },
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "kind",
            "type": "u8"
          },
          {
            "name": "pad",
            "type": {
              "array": [
                "u8",
                7
              ]
            }
          },
          {
            "name": "data",
            "type": {
              "array": [
                "u64",
                17
              ]
            }
          }
        ]
      }
    },
    {
      "name": "anyNode",
      "docs": [
        "Critbit node. tag: 0 unused, 1 inner, 2 leaf, 3 free; data is tag-specific."
      ],
      "serialization": "bytemuck",
      "repr": {
        "kind": "c"
      },
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "tag",
            "type": "u32"
          },
          {
            "name": "pad",
            "type": "u32"
          },
          {
            "name": "data",
            "type": {
              "array": [
                "u64",
                9
              ]
            }
          }
        ]
      }
    },
    {
      "name": "bookSide",
      "docs": [
        "One side of the order book."
      ],
      "serialization": "bytemuck",
      "repr": {
        "kind": "c"
      },
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "docs": [
              "Owning market."
            ],
            "type": "pubkey"
          },
          {
            "name": "side",
            "docs": [
              "0 = bids, 1 = asks."
            ],
            "type": "u8"
          },
          {
            "name": "padding",
            "docs": [
              "Explicit padding to 8-byte alignment."
            ],
            "type": {
              "array": [
                "u8",
                7
              ]
            }
          },
          {
            "name": "tree",
            "docs": [
              "Resting orders."
            ],
            "type": {
              "defined": {
                "name": "critbitTree"
              }
            }
          }
        ]
      }
    },
    {
      "name": "critbitTree",
      "docs": [
        "Critbit tree of resting orders keyed by order id."
      ],
      "serialization": "bytemuck",
      "repr": {
        "kind": "c"
      },
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "root",
            "type": "u32"
          },
          {
            "name": "leafCount",
            "type": "u32"
          },
          {
            "name": "freeListHead",
            "type": "u32"
          },
          {
            "name": "freeListLen",
            "type": "u32"
          },
          {
            "name": "bumpIndex",
            "type": "u32"
          },
          {
            "name": "pad",
            "type": "u32"
          },
          {
            "name": "nodes",
            "type": {
              "array": [
                {
                  "defined": {
                    "name": "anyNode"
                  }
                },
                1023
              ]
            }
          }
        ]
      }
    },
    {
      "name": "eventQueue",
      "docs": [
        "Ring buffer of events awaiting the crank."
      ],
      "serialization": "bytemuck",
      "repr": {
        "kind": "c"
      },
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "head",
            "type": "u32"
          },
          {
            "name": "count",
            "type": "u32"
          },
          {
            "name": "seqNum",
            "type": "u64"
          },
          {
            "name": "events",
            "type": {
              "array": [
                {
                  "defined": {
                    "name": "anyEvent"
                  }
                },
                256
              ]
            }
          }
        ]
      }
    },
    {
      "name": "eventQueueAccount",
      "docs": [
        "Fill/out events awaiting the crank."
      ],
      "serialization": "bytemuck",
      "repr": {
        "kind": "c"
      },
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "docs": [
              "Owning market."
            ],
            "type": "pubkey"
          },
          {
            "name": "queue",
            "docs": [
              "The ring buffer."
            ],
            "type": {
              "defined": {
                "name": "eventQueue"
              }
            }
          }
        ]
      }
    },
    {
      "name": "eventsConsumed",
      "docs": [
        "The crank processed events. (Informational.)"
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "docs": [
              "Market address."
            ],
            "type": "pubkey"
          },
          {
            "name": "count",
            "docs": [
              "Events processed."
            ],
            "type": "u16"
          },
          {
            "name": "remaining",
            "docs": [
              "Events still queued."
            ],
            "type": "u32"
          }
        ]
      }
    },
    {
      "name": "feesCollected",
      "docs": [
        "Fees were collected. (Informational.)"
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "docs": [
              "Market address."
            ],
            "type": "pubkey"
          },
          {
            "name": "amount",
            "docs": [
              "Quote atoms collected."
            ],
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "fillRecord",
      "docs": [
        "One fill of an incoming order against a resting maker order."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "seqNum",
            "docs": [
              "Event-queue sequence number; `(market, seq_num)` identifies the fill."
            ],
            "type": "u64"
          },
          {
            "name": "maker",
            "docs": [
              "Maker open-orders account."
            ],
            "type": "pubkey"
          },
          {
            "name": "makerOrderId",
            "docs": [
              "Maker order id."
            ],
            "type": "u128"
          },
          {
            "name": "makerClientOrderId",
            "docs": [
              "Maker client order id."
            ],
            "type": "u64"
          },
          {
            "name": "price",
            "docs": [
              "Execution price (ticks): always the maker's price."
            ],
            "type": "u64"
          },
          {
            "name": "quantity",
            "docs": [
              "Lots filled."
            ],
            "type": "u64"
          },
          {
            "name": "makerOut",
            "docs": [
              "Whether the maker order is now fully filled."
            ],
            "type": "bool"
          }
        ]
      }
    },
    {
      "name": "fundsMoved",
      "docs": [
        "Tokens moved between a user and the vaults. (Informational.)"
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "docs": [
              "Market address."
            ],
            "type": "pubkey"
          },
          {
            "name": "openOrders",
            "docs": [
              "Open-orders account."
            ],
            "type": "pubkey"
          },
          {
            "name": "kind",
            "docs": [
              "0 deposit, 1 withdraw, 2 settle."
            ],
            "type": "u8"
          },
          {
            "name": "baseAmount",
            "docs": [
              "Base atoms."
            ],
            "type": "u64"
          },
          {
            "name": "quoteAmount",
            "docs": [
              "Quote atoms."
            ],
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "initializeMarketArgs",
      "docs": [
        "Numeric configuration of a new market."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "baseLotSize",
            "docs": [
              "Base atoms per lot."
            ],
            "type": "u64"
          },
          {
            "name": "quoteTickSize",
            "docs": [
              "Quote atoms per lot per price tick."
            ],
            "type": "u64"
          },
          {
            "name": "takerFeeBps",
            "docs": [
              "Taker fee (bps, at most 1000)."
            ],
            "type": "u16"
          },
          {
            "name": "makerFeeBps",
            "docs": [
              "Maker fee (bps, at most the taker fee)."
            ],
            "type": "u16"
          }
        ]
      }
    },
    {
      "name": "market",
      "docs": [
        "Market configuration and accounting."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "authority",
            "docs": [
              "Admin allowed to collect fees."
            ],
            "type": "pubkey"
          },
          {
            "name": "baseMint",
            "docs": [
              "Base mint."
            ],
            "type": "pubkey"
          },
          {
            "name": "quoteMint",
            "docs": [
              "Quote mint."
            ],
            "type": "pubkey"
          },
          {
            "name": "baseVault",
            "docs": [
              "Base vault (PDA token account)."
            ],
            "type": "pubkey"
          },
          {
            "name": "quoteVault",
            "docs": [
              "Quote vault (PDA token account)."
            ],
            "type": "pubkey"
          },
          {
            "name": "bids",
            "docs": [
              "Bid side."
            ],
            "type": "pubkey"
          },
          {
            "name": "asks",
            "docs": [
              "Ask side."
            ],
            "type": "pubkey"
          },
          {
            "name": "eventQueue",
            "docs": [
              "Event queue."
            ],
            "type": "pubkey"
          },
          {
            "name": "baseLotSize",
            "docs": [
              "Base atoms per lot."
            ],
            "type": "u64"
          },
          {
            "name": "quoteTickSize",
            "docs": [
              "Quote atoms per lot per tick."
            ],
            "type": "u64"
          },
          {
            "name": "takerFeeBps",
            "docs": [
              "Taker fee in basis points."
            ],
            "type": "u16"
          },
          {
            "name": "makerFeeBps",
            "docs": [
              "Maker fee in basis points."
            ],
            "type": "u16"
          },
          {
            "name": "baseDecimals",
            "docs": [
              "Base mint decimals (for `transfer_checked`)."
            ],
            "type": "u8"
          },
          {
            "name": "quoteDecimals",
            "docs": [
              "Quote mint decimals (for `transfer_checked`)."
            ],
            "type": "u8"
          },
          {
            "name": "feesAccrued",
            "docs": [
              "Fees accrued and not yet collected, in quote atoms."
            ],
            "type": "u64"
          },
          {
            "name": "feesCollected",
            "docs": [
              "Fees collected over the market's lifetime, in quote atoms."
            ],
            "type": "u64"
          },
          {
            "name": "orderSeq",
            "docs": [
              "Next order sequence number (makes order ids unique)."
            ],
            "type": "u64"
          },
          {
            "name": "bump",
            "docs": [
              "Market PDA bump."
            ],
            "type": "u8"
          },
          {
            "name": "authorityBump",
            "docs": [
              "Market authority PDA bump."
            ],
            "type": "u8"
          },
          {
            "name": "baseVaultBump",
            "docs": [
              "Base vault PDA bump."
            ],
            "type": "u8"
          },
          {
            "name": "quoteVaultBump",
            "docs": [
              "Quote vault PDA bump."
            ],
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "marketInitialized",
      "docs": [
        "A market was created. (Indexed.)"
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "docs": [
              "Market address."
            ],
            "type": "pubkey"
          },
          {
            "name": "authority",
            "docs": [
              "Market authority (fee collector)."
            ],
            "type": "pubkey"
          },
          {
            "name": "baseMint",
            "docs": [
              "Base mint."
            ],
            "type": "pubkey"
          },
          {
            "name": "quoteMint",
            "docs": [
              "Quote mint."
            ],
            "type": "pubkey"
          },
          {
            "name": "bids",
            "docs": [
              "Bids book side."
            ],
            "type": "pubkey"
          },
          {
            "name": "asks",
            "docs": [
              "Asks book side."
            ],
            "type": "pubkey"
          },
          {
            "name": "eventQueue",
            "docs": [
              "Event queue."
            ],
            "type": "pubkey"
          },
          {
            "name": "baseDecimals",
            "docs": [
              "Base mint decimals."
            ],
            "type": "u8"
          },
          {
            "name": "quoteDecimals",
            "docs": [
              "Quote mint decimals."
            ],
            "type": "u8"
          },
          {
            "name": "baseLotSize",
            "docs": [
              "Base atoms per lot."
            ],
            "type": "u64"
          },
          {
            "name": "quoteTickSize",
            "docs": [
              "Quote atoms per lot per tick."
            ],
            "type": "u64"
          },
          {
            "name": "takerFeeBps",
            "docs": [
              "Taker fee (bps)."
            ],
            "type": "u16"
          },
          {
            "name": "makerFeeBps",
            "docs": [
              "Maker fee (bps)."
            ],
            "type": "u16"
          },
          {
            "name": "timestamp",
            "docs": [
              "Unix timestamp."
            ],
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "openOrders",
      "docs": [
        "A user's balances and resting orders on one market."
      ],
      "serialization": "bytemuck",
      "repr": {
        "kind": "c"
      },
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "owner",
            "docs": [
              "Wallet that controls this account."
            ],
            "type": "pubkey"
          },
          {
            "name": "market",
            "docs": [
              "Market this account trades on."
            ],
            "type": "pubkey"
          },
          {
            "name": "bump",
            "docs": [
              "PDA bump."
            ],
            "type": "u8"
          },
          {
            "name": "padding",
            "docs": [
              "Explicit padding to 8-byte alignment."
            ],
            "type": {
              "array": [
                "u8",
                7
              ]
            }
          },
          {
            "name": "state",
            "docs": [
              "Balances and order slots."
            ],
            "type": {
              "defined": {
                "name": "openOrdersState"
              }
            }
          }
        ]
      }
    },
    {
      "name": "openOrdersState",
      "docs": [
        "A trader's free/locked balances and resting orders."
      ],
      "serialization": "bytemuck",
      "repr": {
        "kind": "c"
      },
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "baseFree",
            "type": "u64"
          },
          {
            "name": "baseLocked",
            "type": "u64"
          },
          {
            "name": "quoteFree",
            "type": "u64"
          },
          {
            "name": "quoteLocked",
            "type": "u64"
          },
          {
            "name": "slots",
            "type": {
              "array": [
                {
                  "defined": {
                    "name": "orderSlot"
                  }
                },
                32
              ]
            }
          }
        ]
      }
    },
    {
      "name": "orderPlaced",
      "docs": [
        "An order was placed, with everything it did to the book. (Indexed.)"
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "docs": [
              "Market address."
            ],
            "type": "pubkey"
          },
          {
            "name": "openOrders",
            "docs": [
              "Taker open-orders account."
            ],
            "type": "pubkey"
          },
          {
            "name": "owner",
            "docs": [
              "Wallet that signed."
            ],
            "type": "pubkey"
          },
          {
            "name": "side",
            "docs": [
              "0 = bid, 1 = ask."
            ],
            "type": "u8"
          },
          {
            "name": "orderType",
            "docs": [
              "0 limit, 1 post-only, 2 IOC, 3 FOK."
            ],
            "type": "u8"
          },
          {
            "name": "limitPrice",
            "docs": [
              "Limit price (ticks)."
            ],
            "type": "u64"
          },
          {
            "name": "maxBaseLots",
            "docs": [
              "Requested quantity (lots)."
            ],
            "type": "u64"
          },
          {
            "name": "clientOrderId",
            "docs": [
              "Client order id."
            ],
            "type": "u64"
          },
          {
            "name": "baseLotsFilled",
            "docs": [
              "Lots filled immediately."
            ],
            "type": "u64"
          },
          {
            "name": "quoteNotional",
            "docs": [
              "Quote notional of those fills."
            ],
            "type": "u64"
          },
          {
            "name": "takerFee",
            "docs": [
              "Taker fee paid."
            ],
            "type": "u64"
          },
          {
            "name": "postedOrderId",
            "docs": [
              "Id of the posted remainder, if any."
            ],
            "type": {
              "option": "u128"
            }
          },
          {
            "name": "postedBaseLots",
            "docs": [
              "Lots posted."
            ],
            "type": "u64"
          },
          {
            "name": "expiredBaseLots",
            "docs": [
              "Lots that neither filled nor posted."
            ],
            "type": "u64"
          },
          {
            "name": "timestamp",
            "docs": [
              "Unix timestamp."
            ],
            "type": "u64"
          },
          {
            "name": "fills",
            "docs": [
              "Fills, in execution order."
            ],
            "type": {
              "vec": {
                "defined": {
                  "name": "fillRecord"
                }
              }
            }
          },
          {
            "name": "removed",
            "docs": [
              "Resting orders removed by self-trade prevention or eviction."
            ],
            "type": {
              "vec": {
                "defined": {
                  "name": "removedOrder"
                }
              }
            }
          }
        ]
      }
    },
    {
      "name": "orderSlot",
      "docs": [
        "One resting order owned by an open-orders account."
      ],
      "serialization": "bytemuck",
      "repr": {
        "kind": "c"
      },
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "orderId",
            "type": {
              "defined": {
                "name": "podU128"
              }
            }
          },
          {
            "name": "clientOrderId",
            "type": "u64"
          },
          {
            "name": "side",
            "type": "u8"
          },
          {
            "name": "isUsed",
            "type": "u8"
          },
          {
            "name": "pad",
            "type": {
              "array": [
                "u8",
                6
              ]
            }
          }
        ]
      }
    },
    {
      "name": "orderTypeArg",
      "docs": [
        "Order type argument."
      ],
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "limit"
          },
          {
            "name": "postOnly"
          },
          {
            "name": "immediateOrCancel"
          },
          {
            "name": "fillOrKill"
          }
        ]
      }
    },
    {
      "name": "ordersCancelled",
      "docs": [
        "Resting orders were cancelled by their owner. (Indexed.)"
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "docs": [
              "Market address."
            ],
            "type": "pubkey"
          },
          {
            "name": "timestamp",
            "docs": [
              "Unix timestamp."
            ],
            "type": "u64"
          },
          {
            "name": "orders",
            "docs": [
              "The cancelled orders (reason [`cancel_reason::OWNER`])."
            ],
            "type": {
              "vec": {
                "defined": {
                  "name": "removedOrder"
                }
              }
            }
          }
        ]
      }
    },
    {
      "name": "placeOrderArgs",
      "docs": [
        "Arguments of `place_order`."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "side",
            "docs": [
              "Bid or ask."
            ],
            "type": {
              "defined": {
                "name": "sideArg"
              }
            }
          },
          {
            "name": "limitPrice",
            "docs": [
              "Limit price in ticks."
            ],
            "type": "u64"
          },
          {
            "name": "maxBaseLots",
            "docs": [
              "Quantity in base lots."
            ],
            "type": "u64"
          },
          {
            "name": "orderType",
            "docs": [
              "Order type."
            ],
            "type": {
              "defined": {
                "name": "orderTypeArg"
              }
            }
          },
          {
            "name": "selfTrade",
            "docs": [
              "Self-trade prevention."
            ],
            "type": {
              "defined": {
                "name": "selfTradeArg"
              }
            }
          },
          {
            "name": "clientOrderId",
            "docs": [
              "Client order id."
            ],
            "type": "u64"
          },
          {
            "name": "maxFills",
            "docs": [
              "Maximum makers to match against (1..=64)."
            ],
            "type": "u16"
          }
        ]
      }
    },
    {
      "name": "podU128",
      "docs": [
        "u128 as two little-endian u64 words (low word first), 8-byte aligned."
      ],
      "serialization": "bytemuck",
      "repr": {
        "kind": "c"
      },
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "words",
            "type": {
              "array": [
                "u64",
                2
              ]
            }
          }
        ]
      }
    },
    {
      "name": "removedOrder",
      "docs": [
        "A resting order that left the book without trading."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "openOrders",
            "docs": [
              "Owner open-orders account."
            ],
            "type": "pubkey"
          },
          {
            "name": "orderId",
            "docs": [
              "Order id."
            ],
            "type": "u128"
          },
          {
            "name": "clientOrderId",
            "docs": [
              "Client order id."
            ],
            "type": "u64"
          },
          {
            "name": "side",
            "docs": [
              "0 = bid, 1 = ask."
            ],
            "type": "u8"
          },
          {
            "name": "baseLots",
            "docs": [
              "Lots that were still resting."
            ],
            "type": "u64"
          },
          {
            "name": "reason",
            "docs": [
              "See [`cancel_reason`]."
            ],
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "selfTradeArg",
      "docs": [
        "Self-trade prevention argument."
      ],
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "cancelResting"
          },
          {
            "name": "cancelTaking"
          },
          {
            "name": "abortTransaction"
          }
        ]
      }
    },
    {
      "name": "sideArg",
      "docs": [
        "Order side argument."
      ],
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "bid"
          },
          {
            "name": "ask"
          }
        ]
      }
    }
  ]
};
