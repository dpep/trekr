module Perk
  def label = :perk
end

class Record
  def self.label = :record
end

class Account < Record
  after_initialize { singleton_class.include(Perk) }
  after_initialize { Account.include(Perk) }

  def self.show
    label
  end
end
