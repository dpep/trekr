class Base
  include Scoping

  def self.find
    defaults?
  end
end
