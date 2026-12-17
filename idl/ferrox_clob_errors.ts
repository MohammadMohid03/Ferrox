
export const FerroxClobErrorCode = {
  Overflow: 6000,
  InvalidPrice: 6001,
  InvalidQuantity: 6002,
  InvalidMarketParams: 6003,
  InvalidMatchLimit: 6004,
  InvalidEnumValue: 6005,
  BookFull: 6006,
  EventQueueFull: 6007,
  EventQueueEmpty: 6008,
  DuplicateOrderId: 6009,
  OrderNotFound: 6010,
  TooManyOpenOrders: 6011,
  InsufficientFunds: 6012,
  PostOnlyWouldCross: 6013,
  FillOrKillNotFilled: 6014,
  SelfTrade: 6015,
  InvariantViolation: 6016,
  SameMint: 6017,
  DuplicateBookAccount: 6018,
  InvalidAccountSize: 6019,
  UnsupportedMintExtension: 6020,
  ZeroAmount: 6021,
  MissingOpenOrdersAccount: 6022,
  WrongMarket: 6023,
  AccountNotWritable: 6024,
  NoFeesToCollect: 6025,
  InvalidTimestamp: 6026
};

export type FerroxClobErrorName = keyof typeof FerroxClobErrorCode;
