class Record
  def self.foo; end
  def self.bar; end
  def self.baz; end
  def self.qux; end
  def self.lone; end
  def save; end
end

module Tracked
  extend ActiveSupport::Concern

  def self.helper
    foo
  end

  class << self
    def other_helper
      qux
    end
  end

  class_methods do
    def setup
      baz
    end
  end

  module ClassMethods
    def teardown
      bar
    end
  end

  def persist
    lone
  end
end

module Plain
  module ClassMethods
    def build
      lone
    end
  end
end

class Order < Record
  include Tracked
  include Plain
end
Tracked.helper
Tracked.other_helper
Order.setup
Order.teardown
