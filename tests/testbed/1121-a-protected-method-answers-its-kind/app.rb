class Account
  def compare(other)
    Account.new.balance
  end

  def self.audit
    Account.new.balance
  end

  protected

  def balance; end
end

class Savings < Account
  def peek
    Account.new.balance
  end
end

class Teller
  def peek
    Account.new.balance
  end
end

module Ranked
  protected def rank; end
end

class Player
  include Ranked
end

class Judge
  def score
    Player.new.rank
  end
end

class Referee < Judge
  include Ranked
end

Account.new.balance
