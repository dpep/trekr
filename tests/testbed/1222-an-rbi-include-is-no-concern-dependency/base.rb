class Base
  include Scoping

  def self.find
    attrs?
  end

  def load
    self.class.attrs?
  end
end
