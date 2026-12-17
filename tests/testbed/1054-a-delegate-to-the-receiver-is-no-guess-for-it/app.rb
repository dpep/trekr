class Account
  def unavailable?
    true
  end
end

class AccountSerializer
  attr_reader :object

  def fields
    object.unavailable? ? [] : [:id]
  end

  delegate :unavailable?, to: :object
end
