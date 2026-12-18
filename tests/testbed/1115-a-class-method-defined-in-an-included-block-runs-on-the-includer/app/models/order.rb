class Record
  def self.k_a; end
  def self.k_c; end
end

module Outer
  extend ActiveSupport::Concern

  included do
    def self.from_inc
      k_c
    end

    class << self
      def y
        k_a
      end
    end
  end
end

class Order < Record
  include Outer
end
